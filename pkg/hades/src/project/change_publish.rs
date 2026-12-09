//! Durable preparation of reduced collaborator artifacts for publication.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetMemberAuthorityInput, ListMembersInput, ListShareGrantsInput, dispatch_get_member_authority,
    dispatch_list_members, dispatch_list_share_grants,
};
use aves::coordination::{
    BlobHash, ChangeRegistered, DomainId, EnvelopeRef, MachineId, RecordHash, ShareScope, UserId,
};
use aves::machine::ContentRoot;
use aves::machine::messages::{
    ImportContentInput, ReadMachineStatusInput, dispatch_import_content, dispatch_read_machine_status,
};
use aves::utils::database::connect_database;
use uuid::Uuid;

use crate::ticket::archive_artifact::collaborator::{CollaboratorArtifact, FORMAT_VERSION, decode, encode, validate};

use super::share_coverage::{CoveredMachine, covered_machines, covered_users};
use super::sharing_work::SharingWork;
use super::types::ProjectError;
use super::workspace::{WorkspaceError, YachWorkspaceHook, publish_collaborator_archive};
use crate::user::{GetUserPublicIdentityInput, dispatch_get_user_public_identity};
use crate::utils::database::open_local_db;

const TICKET_PROJECT: &str = include_str!("queries/change_publish_ticket_project.sql");

/// Publish an independently reduced artifact and enqueue its chain registration.
pub(super) async fn publish_collaborator_change(
    hook: &YachWorkspaceHook,
    data_dir: &Path,
    context: &BusRpcContext,
    artifact: &CollaboratorArtifact,
) -> Result<(Uuid, String), ProjectError> {
    validate(artifact, &artifact.project_id, &artifact.ticket_id)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let project = Uuid::parse_str(&artifact.project_id).map_err(|_| ProjectError::TaskDataInvalid)?;
    let ticket = Uuid::parse_str(&artifact.ticket_id).map_err(|_| ProjectError::TaskDataInvalid)?;
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(TICKET_PROJECT, (artifact.ticket_id.as_str(),))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(ProjectError::TicketProjectMismatch)?;
    if row.get::<String>(0)? != artifact.project_id {
        return Err(ProjectError::TicketProjectMismatch);
    }
    drop(rows);
    let sharing = SharingWork {
        config_dir: data_dir.to_owned(),
        context: context.clone(),
        signer: None,
    };
    let binding = sharing
        .binding(&artifact.project_id)
        .await?
        .ok_or(ProjectError::SharedRecordPending)?;
    if binding.state != "enabled" {
        return Err(ProjectError::SharedRecordPending);
    }
    let (id, digest, _) = prepare_collaborator_change(hook, data_dir, binding.domain, artifact).await?;
    let (existing, _) = hook.reserved_change_status(id).await?;
    if existing.is_some() {
        hook.reconcile_change_registrations().await?;
        let (_, state) = hook.reserved_change_status(id).await?;
        return Ok((id, state));
    }
    let owner = dispatch_get_user_public_identity(context, GetUserPublicIdentityInput {})
        .await
        .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
        .identity
        .user_id
        .ok_or(ProjectError::SharingNotOwner)?;
    let scopes = [
        ShareScope::Ticket(*ticket.as_bytes()),
        ShareScope::Project(*project.as_bytes()),
    ];
    let recipients = read_recipients(context, binding.domain, owner, &scopes).await?;
    if recipients.is_empty() {
        return Err(ProjectError::SharedRecordPending);
    }
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?
        .status;
    let publisher = MachineId(*status.transport_identity.public_key().as_bytes());
    let issuers = recipients
        .iter()
        .map(|recipient| recipient.issuer.clone())
        .collect();
    let published = publish_collaborator_archive(data_dir, context, id, FORMAT_VERSION, issuers).await?;
    let ContentRoot::Raw(root) = published.root else {
        return Err(WorkspaceError::JobRecordDescriptorInvalid.into());
    };
    if published.envelopes.len() != recipients.len() {
        return Err(WorkspaceError::JobRecordDescriptorMismatch.into());
    }
    let mut envelopes = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        let envelope = published
            .envelopes
            .iter()
            .find(|envelope| envelope.recipient == recipient.issuer)
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?;
        let bytes = serde_json::to_vec(envelope)?;
        let digest = blake3::hash(&bytes);
        let reference = digest.to_hex().to_string();
        let tag = [
            "yach-change-envelope-",
            id.to_string().as_str(),
            "-",
            reference.as_str(),
        ]
        .concat();
        let imported = dispatch_import_content(context, ImportContentInput { tag, bytes })
            .await
            .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?
            .root;
        if !matches!(imported, ContentRoot::Raw(hash) if hash.as_bytes() == digest.as_bytes()) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch.into());
        }
        envelopes.push(EnvelopeRef {
            target_machine: recipient.machine,
            certificate_revision: recipient.revision,
            envelope_reference: reference,
            envelope_digest: RecordHash(*digest.as_bytes()),
        });
    }
    let record = ChangeRegistered {
        domain: binding.domain,
        owner,
        publisher,
        change_id: *id.as_bytes(),
        blob: BlobHash(*root.as_bytes()),
        format_version: FORMAT_VERSION,
        envelopes,
    };
    hook.register_change(&artifact.ticket_id, "collaborator", &digest, &record)
        .await?;
    hook.reconcile_change_registrations().await?;
    let (_, state) = hook.reserved_change_status(id).await?;
    Ok((id, state))
}

async fn read_recipients(
    context: &BusRpcContext,
    domain: DomainId,
    owner: UserId,
    scopes: &[ShareScope],
) -> Result<Vec<CoveredMachine>, ProjectError> {
    let mut grants = Vec::new();
    for scope in scopes {
        grants.extend(
            dispatch_list_share_grants(
                context,
                ListShareGrantsInput {
                    domain,
                    scope: Some(*scope),
                    recipient: None,
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records,
        );
    }
    let members = dispatch_list_members(context, ListMembersInput { domain })
        .await
        .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
        .records;
    let mut authorities = BTreeMap::new();
    for member in covered_users(domain, owner, scopes, &grants, &members) {
        let authority = dispatch_get_member_authority(context, GetMemberAuthorityInput { domain, member })
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .authority
            .ok_or(ProjectError::SharedRecordPending)?;
        authorities.insert(member, authority);
    }
    let machines = covered_machines(domain, owner, scopes, &grants, &members, &authorities)?;
    let issuers: BTreeSet<_> = machines
        .iter()
        .map(|machine| machine.issuer.to_string())
        .collect();
    if issuers.len() != machines.len() {
        return Err(ProjectError::SharingMalformedRecord);
    }
    Ok(machines)
}

/// Validate and reserve a reduced artifact before any encryption or import.
pub(super) async fn prepare_collaborator_change(
    hook: &YachWorkspaceHook,
    data_dir: &Path,
    domain: DomainId,
    artifact: &CollaboratorArtifact,
) -> Result<(Uuid, String, PathBuf), WorkspaceError> {
    validate(artifact, &artifact.project_id, &artifact.ticket_id)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let canonical = serde_json::to_vec(artifact).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let digest = blake3::hash(&canonical).to_hex().to_string();
    let id = hook
        .reserve_change(&artifact.ticket_id, "collaborator", &digest, domain, FORMAT_VERSION)
        .await?;
    let path = prepare_collaborator_file(data_dir, id, &artifact.project_id, &artifact.ticket_id, artifact)?;
    Ok((id, digest, path))
}

/// Persist only bytes produced by validating and encoding the typed collaborator artifact.
pub(super) fn prepare_collaborator_file(
    data_dir: &Path,
    change_id: Uuid,
    project_id: &str,
    ticket_id: &str,
    artifact: &CollaboratorArtifact,
) -> Result<PathBuf, WorkspaceError> {
    validate(artifact, project_id, ticket_id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let bytes = encode(artifact).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let directory = data_dir.join("collaborator_changes");
    fs::create_dir_all(&directory).map_err(|source| WorkspaceError::WorkspaceIo {
        path: directory.clone(),
        source,
    })?;
    let path = directory.join([change_id.to_string().as_str(), ".parquet"].concat());
    let temporary = directory.join(
        [
            ".",
            change_id.to_string().as_str(),
            ".",
            Uuid::new_v4().to_string().as_str(),
            ".tmp",
        ]
        .concat(),
    );
    let write = || -> std::io::Result<()> {
        let mut file = File::create_new(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        match fs::hard_link(&temporary, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        File::open(&directory)?.sync_all()?;
        Ok(())
    };
    let result = write().map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.clone(),
        source,
    });
    let _ = fs::remove_file(&temporary);
    result?;
    let metadata = fs::symlink_metadata(&path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.clone(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    let stored = fs::read(&path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.clone(),
        source,
    })?;
    let decoded = decode(&stored, FORMAT_VERSION).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let retained = serde_json::to_vec(&decoded).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let expected = serde_json::to_vec(artifact).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    if blake3::hash(&retained) != blake3::hash(&expected) {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::DomainId;
    use aves::utils::database::connect_database;
    use aves::utils::test_support::MockBus;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{prepare_collaborator_change, prepare_collaborator_file, publish_collaborator_change};
    use crate::project::workspace::YachWorkspaceHook;
    use crate::ticket::archive_artifact::collaborator::{CollaboratorArtifact, CollaboratorFile, CollaboratorTree};
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    fn artifact() -> CollaboratorArtifact {
        CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches: vec![],
            accepted_tree: None,
            tasks: vec![],
            documents: vec![],
        }
    }

    #[test]
    fn preparation_is_create_only_and_refuses_changed_content() {
        let temp = TempDir::new().unwrap();
        let id = Uuid::new_v4();
        let mut value = artifact();
        let path = prepare_collaborator_file(temp.path(), id, "project", "ticket", &value).unwrap();
        let original = std::fs::read(&path).unwrap();
        assert_eq!(
            prepare_collaborator_file(temp.path(), id, "project", "ticket", &value).unwrap(),
            path
        );
        value.title = "different".into();
        assert!(prepare_collaborator_file(temp.path(), id, "project", "ticket", &value).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(prepare_collaborator_file(temp.path(), Uuid::new_v4(), "other", "ticket", &value).is_err());
    }

    #[tokio::test]
    async fn reservation_and_preparation_reuse_the_same_change() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings);
        let first = prepare_collaborator_change(&hook, temp.path(), DomainId([1; 32]), &artifact())
            .await
            .unwrap();
        let second = prepare_collaborator_change(&hook, temp.path(), DomainId([1; 32]), &artifact())
            .await
            .unwrap();
        assert_eq!(first, second);
        let mut invalid = serde_json::to_value(artifact()).unwrap();
        invalid["private_session"] = serde_json::json!("not allowed");
        assert!(serde_json::from_value::<CollaboratorArtifact>(invalid).is_err());
    }

    #[tokio::test]
    async fn invalid_artifact_never_reaches_machine_bus() {
        let temp = TempDir::new().unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings);
        let (sender, mut bus) = MockBus::new(1);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let mut value = artifact();
        value.accepted_tree = Some(CollaboratorTree {
            commit_id: "commit".into(),
            files: vec![CollaboratorFile {
                path: "../private".into(),
                mode: 0o100644,
                bytes: vec![],
            }],
        });
        assert!(
            publish_collaborator_change(&hook, temp.path(), &context, &value)
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), bus.recv_request())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn repeated_publication_reuses_registered_descriptor_and_identity() {
        use aves::coordination::{
            BlobHash, ChangeRegistered, EnvelopeRef, GenesisFingerprint, MachineId, RecordHash, UserId,
        };

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut value = artifact();
        value.project_id = Uuid::new_v4().to_string();
        value.ticket_id = Uuid::new_v4().to_string();
        connection
            .execute(
                "INSERT INTO projects(id, name, created_at) VALUES (?1, 'fixture', 0)",
                (value.project_id.as_str(),),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES (?1, ?2, 'fixture', 'completed', 1, 'shape')", (value.ticket_id.as_str(), value.project_id.as_str())).await.unwrap();
        let domain = DomainId([1; 32]);
        let owner = UserId([2; 32]);
        connection.execute("INSERT INTO project_collective_bindings(project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES (?1, ?2, ?3, ?4, 'enabled')", (value.project_id.as_str(), serde_json::to_string(&domain).unwrap(), serde_json::to_string(&owner).unwrap(), serde_json::to_string(&GenesisFingerprint([3; 32])).unwrap())).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings);
        let (id, digest, _) = prepare_collaborator_change(&hook, temp.path(), domain, &value)
            .await
            .unwrap();
        let record = ChangeRegistered {
            domain,
            owner,
            publisher: MachineId([4; 32]),
            change_id: *id.as_bytes(),
            blob: BlobHash([5; 32]),
            format_version: super::FORMAT_VERSION,
            envelopes: vec![EnvelopeRef {
                target_machine: MachineId([6; 32]),
                certificate_revision: 3,
                envelope_reference: "reference".into(),
                envelope_digest: RecordHash([7; 32]),
            }],
        };
        hook.register_change(&value.ticket_id, "collaborator", &digest, &record)
            .await
            .unwrap();
        let (sender, _bus) = MockBus::new(1);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let first = publish_collaborator_change(&hook, temp.path(), &context, &value)
            .await
            .unwrap();
        let second = publish_collaborator_change(&hook, temp.path(), &context, &value)
            .await
            .unwrap();
        assert_eq!(first.0, id);
        assert_eq!(second.0, id);
        let (stored, state) = hook.reserved_change_status(id).await.unwrap();
        assert_eq!(stored.as_ref(), Some(&record));
        assert_eq!(stored.as_ref().unwrap().envelopes[0].target_machine, MachineId([6; 32]));
        assert_eq!(state, "pending-signing");
        let json = serde_json::to_value(stored.unwrap()).unwrap();
        let fields = json.as_object().unwrap();
        assert!(!fields.contains_key("ticket_id"));
        assert!(!fields.contains_key("job_id"));
        assert!(!fields.contains_key("flow_id"));
    }
}
