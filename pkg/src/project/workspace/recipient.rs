//! Issuance of a record wrap to the controller of an existing delegation.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{
    AddContentRecipientInput, ReadContentInput, ReadContentRecipientsInput, ReadMachineStatusInput,
    dispatch_add_content_recipient, dispatch_read_content, dispatch_read_content_recipients,
    dispatch_read_machine_status,
};
use aves::machine::{ContentEnvelope, ContentHash, ContentRoot, EncryptedContent, MachineError, MachineStatus};
use aves::utils::database::connect_database;

use super::publish::PublishedRecord;
use crate::application_ui::labels::workspace as labels;
use crate::project::delegation::{DelegationError, RecordReadGrant, authorize_record_reader, ensure_machine_active};
use crate::utils::database::open_local_db;

const DESCRIPTOR: &str = include_str!("queries/record_recipient_descriptor.sql");
const INSERT: &str = include_str!("queries/record_recipient_insert.sql");
const GET: &str = include_str!("queries/record_recipient_get.sql");
const COVERAGE_CANDIDATES: &str = include_str!("queries/record_coverage_candidates.sql");
const COVERAGE_PENDING: &str = include_str!("queries/record_coverage_pending.sql");
const COVERAGE_ISSUED: &str = include_str!("queries/record_coverage_issued.sql");
const COVERAGE_GET: &str = include_str!("queries/record_coverage_get.sql");

/// Recipient authorization, storage, or Machine failed; no content key is exposed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RecordRecipientError {
    /// Recipient authority or machine admission does not permit issuance.
    #[error("{}", labels::RECORD_RECIPIENT_DENIED)]
    Denied,
    /// A required machine has been removed.
    #[error("{}", crate::application_ui::labels::project::MACHINE_REMOVED)]
    MachineRemoved,
    /// Record, content, or recipient data is missing or invalid.
    #[error("{}", labels::RECORD_RECIPIENT_FAILED)]
    Invalid,
    /// Delegation authorization or journal access failed.
    #[error("{}", labels::RECORD_RECIPIENT_FAILED)]
    Delegation(#[source] DelegationError),
    /// A Machine service operation failed.
    #[error("{}", labels::RECORD_RECIPIENT_FAILED)]
    Machine(#[source] MachineError),
    /// Storage, serialization, or clock access failed.
    #[error("{}", labels::RECORD_RECIPIENT_FAILED)]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

fn storage(error: impl std::error::Error + Send + Sync + 'static) -> RecordRecipientError {
    RecordRecipientError::Storage(Box::new(error))
}

fn check_status(status: &MachineStatus, grant: &RecordReadGrant) -> Result<(), RecordRecipientError> {
    if status.transport_identity != grant.executor
        || (grant.controller != grant.executor
            && !status
                .peers
                .admitted_remote_machines
                .contains(&grant.controller.to_string()))
    {
        return Err(RecordRecipientError::Denied);
    }
    Ok(())
}

fn validate_result(
    original: &EncryptedContent,
    result: &EncryptedContent,
    grant: &RecordReadGrant,
) -> Result<Vec<ContentEnvelope>, RecordRecipientError> {
    if original.execution_id != result.execution_id
        || original.format_version != result.format_version
        || original.ciphertext != result.ciphertext
        || !result.envelopes.starts_with(&original.envelopes)
        || !original
            .envelopes
            .iter()
            .any(|item| item.recipient == grant.executor && item.signer == grant.executor)
    {
        return Err(RecordRecipientError::Invalid);
    }
    let added = &result.envelopes[original.envelopes.len()..];
    let already_present = original
        .envelopes
        .iter()
        .any(|item| item.recipient == grant.controller);
    if (already_present && !added.is_empty())
        || (!already_present && added.len() != 1)
        || added
            .iter()
            .any(|item| item.recipient != grant.controller || item.signer != grant.executor)
    {
        return Err(RecordRecipientError::Invalid);
    }
    Ok(added.to_vec())
}

/// Issues only the journal's controller wrap. The caller must bind requester to AuthProjection.issuer.
pub(crate) async fn issue_record_recipient(
    config_dir: &Path,
    bus: &BusRpcContext,
    project_id: &str,
    execution_id: FlowExecutionId,
    requester: &MachineIssuerId,
) -> Result<Vec<ContentEnvelope>, RecordRecipientError> {
    check_machine(config_dir, requester).await?;
    let grant = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(RecordRecipientError::Delegation)?;
    check_machine(config_dir, &grant.executor).await?;
    if &grant.controller != requester {
        return Err(RecordRecipientError::Denied);
    }
    let status = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
        .await
        .map_err(RecordRecipientError::Machine)?
        .status;
    check_status(&status, &grant)?;

    let db = open_local_db(config_dir).await.map_err(storage)?;
    let connection = connect_database(&db).await.map_err(storage)?;
    let execution = execution_id.to_string();
    let mut rows = connection
        .query(DESCRIPTOR, (execution.as_str(),))
        .await
        .map_err(storage)?;
    let row = rows
        .next()
        .await
        .map_err(storage)?
        .ok_or(RecordRecipientError::Invalid)?;
    let json: String = row
        .get::<Option<String>>(0)
        .map_err(storage)?
        .ok_or(RecordRecipientError::Invalid)?;
    let marker: i64 = row.get(1).map_err(storage)?;
    let phase: String = row.get(2).map_err(storage)?;
    let deadline: Option<i64> = row.get(3).map_err(storage)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(storage)?
        .as_secs();
    if marker != 1 || phase != "done" || deadline.is_some_and(|value| value < 0 || now >= value as u64) {
        return Err(RecordRecipientError::Invalid);
    }
    let descriptor: PublishedRecord = serde_json::from_str(&json).map_err(storage)?;
    let ContentRoot::Raw(hash) = descriptor.root else {
        return Err(RecordRecipientError::Invalid);
    };
    if descriptor.execution_id != execution_id || !matches!(descriptor.format_version, 5 | 6) {
        return Err(RecordRecipientError::Invalid);
    }
    let ciphertext = dispatch_read_content(
        bus,
        ReadContentInput {
            hash: ContentHash(hash),
        },
    )
    .await
    .map_err(RecordRecipientError::Machine)?
    .bytes;
    if blake3::hash(&ciphertext).as_bytes() != hash.as_bytes() {
        return Err(RecordRecipientError::Invalid);
    }
    let original = EncryptedContent {
        execution_id: execution.clone(),
        format_version: descriptor.format_version,
        ciphertext,
        envelopes: descriptor.envelopes,
    };
    let issued = dispatch_add_content_recipient(
        bus,
        AddContentRecipientInput {
            content: original.clone(),
            recipient: grant.controller.clone(),
        },
    )
    .await
    .map_err(RecordRecipientError::Machine)?
    .content;
    let added = validate_result(&original, &issued, &grant)?;
    let controller = grant.controller.to_string();
    let encoded = serde_json::to_string(&added).map_err(storage)?;
    let execution_json = serde_json::to_string(&execution_id).map_err(storage)?;
    let controller_json = serde_json::to_string(&grant.controller).map_err(storage)?;
    let executor_json = serde_json::to_string(&grant.executor).map_err(storage)?;
    let changed = connection
        .execute(
            INSERT,
            (
                execution.as_str(),
                controller.as_str(),
                json.as_str(),
                encoded.as_str(),
                execution_json.as_str(),
                project_id,
                controller_json.as_str(),
                executor_json.as_str(),
                grant.controller.to_string(),
                grant.executor.to_string(),
            ),
        )
        .await
        .map_err(storage)?;
    if changed == 0 {
        check_machine(config_dir, &grant.controller).await?;
        check_machine(config_dir, &grant.executor).await?;
        return Err(RecordRecipientError::Denied);
    }
    let mut rows = connection
        .query(GET, (execution.as_str(), controller.as_str()))
        .await
        .map_err(storage)?;
    let row = rows
        .next()
        .await
        .map_err(storage)?
        .ok_or(RecordRecipientError::Invalid)?;
    if row.get::<String>(0).map_err(storage)? != json {
        return Err(RecordRecipientError::Invalid);
    }
    let saved: Vec<ContentEnvelope> = serde_json::from_str(&row.get::<String>(1).map_err(storage)?).map_err(storage)?;
    let mut reconstructed = original.clone();
    reconstructed.envelopes.extend(saved);
    let added = validate_result(&original, &reconstructed, &grant)?;
    dispatch_read_content_recipients(bus, ReadContentRecipientsInput { content: reconstructed })
        .await
        .map_err(RecordRecipientError::Machine)?;
    let current = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(RecordRecipientError::Delegation)?;
    if current != grant {
        return Err(RecordRecipientError::Denied);
    }
    check_machine(config_dir, &grant.controller).await?;
    check_machine(config_dir, &grant.executor).await?;
    let status = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
        .await
        .map_err(RecordRecipientError::Machine)?
        .status;
    check_status(&status, &grant)?;
    let mut rows = connection
        .query(DESCRIPTOR, (execution.as_str(),))
        .await
        .map_err(storage)?;
    let row = rows
        .next()
        .await
        .map_err(storage)?
        .ok_or(RecordRecipientError::Invalid)?;
    let current_json: Option<String> = row.get(0).map_err(storage)?;
    let marker: i64 = row.get(1).map_err(storage)?;
    let phase: String = row.get(2).map_err(storage)?;
    let deadline: Option<i64> = row.get(3).map_err(storage)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(storage)?
        .as_secs();
    if current_json.as_deref() != Some(json.as_str())
        || marker != 1
        || phase != "done"
        || deadline.is_some_and(|value| value < 0 || now >= value as u64)
    {
        return Err(RecordRecipientError::Invalid);
    }
    Ok(added)
}

/// Local coverage counts; issued means a durable local wrap, not chain finality or delivery.
#[derive(Debug, Default)]
pub(crate) struct CoverageProgress {
    pub(crate) pending: usize,
    pub(crate) issued: usize,
}

/// Revisit all eligible landed records; failed wraps remain pending for the next pass.
pub(crate) async fn ensure_coverage(
    config_dir: &Path,
    bus: &BusRpcContext,
    recipient: &MachineIssuerId,
) -> Result<CoverageProgress, RecordRecipientError> {
    check_machine(config_dir, recipient).await?;
    let db = open_local_db(config_dir).await.map_err(storage)?;
    let connection = connect_database(&db).await.map_err(storage)?;
    let recipient_json = serde_json::to_string(recipient).map_err(storage)?;
    let recipient_key = recipient.to_string();
    let mut rows = connection
        .query(COVERAGE_CANDIDATES, (recipient_json.as_str(),))
        .await
        .map_err(storage)?;
    let mut candidates = Vec::new();
    while let Some(row) = rows.next().await.map_err(storage)? {
        candidates.push((
            row.get::<String>(0).map_err(storage)?,
            row.get::<String>(1).map_err(storage)?,
        ));
    }
    drop(rows);
    let mut progress = CoverageProgress::default();
    for (execution, project) in candidates {
        let uuid = uuid::Uuid::parse_str(&execution).map_err(storage)?;
        let execution_id = FlowExecutionId(uuid);
        // Do not create a cursor for ambiguous or revoked journal grants.
        match authorize_record_reader(config_dir, &project, execution_id, recipient).await {
            Ok(_) => {}
            Err(DelegationError::Unauthorized | DelegationError::NotFound) => continue,
            Err(error) => return Err(RecordRecipientError::Delegation(error)),
        }
        connection
            .execute(COVERAGE_PENDING, (execution.as_str(), recipient_key.as_str()))
            .await
            .map_err(storage)?;
        let mut rows = connection
            .query(COVERAGE_GET, (execution.as_str(), recipient_key.as_str()))
            .await
            .map_err(storage)?;
        let row = rows
            .next()
            .await
            .map_err(storage)?
            .ok_or(RecordRecipientError::Invalid)?;
        let issued: i64 = row.get(0).map_err(storage)?;
        drop(rows);
        if issued == 0
            && issue_record_recipient(config_dir, bus, &project, execution_id, recipient)
                .await
                .is_ok()
        {
            connection
                .execute(COVERAGE_ISSUED, (execution.as_str(), recipient_key.as_str()))
                .await
                .map_err(storage)?;
        }
        let mut rows = connection
            .query(COVERAGE_GET, (execution.as_str(), recipient_key.as_str()))
            .await
            .map_err(storage)?;
        let row = rows
            .next()
            .await
            .map_err(storage)?
            .ok_or(RecordRecipientError::Invalid)?;
        match row.get::<i64>(0).map_err(storage)? {
            0 => progress.pending += 1,
            1 => progress.issued += 1,
            _ => return Err(RecordRecipientError::Invalid),
        }
    }
    Ok(progress)
}

async fn check_machine(config_dir: &Path, issuer: &MachineIssuerId) -> Result<(), RecordRecipientError> {
    ensure_machine_active(config_dir, issuer)
        .await
        .map_err(|error| match error {
            DelegationError::MachineRemoved => RecordRecipientError::MachineRemoved,
            other => RecordRecipientError::Delegation(other),
        })
}

#[cfg(test)]
mod tests {
    use aves::auth::MachineIssuerId;
    use aves::machine::{
        ContentEnvelope, ContentHash, EncryptedContent, MachineInventory, MachineRecord, MachineStatus, OnlineState,
        PeerAvailability,
    };
    use aves::utils::database::connect_database;

    use super::{
        COVERAGE_CANDIDATES, COVERAGE_GET, COVERAGE_ISSUED, COVERAGE_PENDING, INSERT, RecordRecipientError,
        check_machine, check_status, validate_result,
    };
    use crate::project::delegation::RecordReadGrant;
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    fn machine(seed: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[seed; 32]).public())
    }

    #[tokio::test]
    async fn removed_recipient_is_refused_before_coverage_or_issuance() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let issuer = machine(1);
        crate::project::delegation::mark_machine_removed(
            dir.path(),
            aves::coordination::MachineId([1; 32]),
            Some(&issuer),
        )
        .await
        .unwrap();
        assert!(matches!(
            check_machine(dir.path(), &issuer).await,
            Err(RecordRecipientError::MachineRemoved)
        ));
        assert!(check_machine(dir.path(), &machine(2)).await.is_ok());
    }

    fn envelope(signer: MachineIssuerId, recipient: MachineIssuerId) -> ContentEnvelope {
        ContentEnvelope {
            signer,
            recipient,
            ciphertext_hash: ContentHash(blake3::hash(b"ciphertext").into()),
            encapsulated_key: [0; 32],
            wrapped_key: vec![0; 48],
            signature: [0; 64],
        }
    }

    fn fixture() -> (RecordReadGrant, EncryptedContent, EncryptedContent) {
        let grant = RecordReadGrant {
            controller: machine(1),
            executor: machine(2),
        };
        let producer = envelope(grant.executor.clone(), grant.executor.clone());
        let original = EncryptedContent {
            execution_id: "execution".into(),
            format_version: 6,
            ciphertext: b"ciphertext".to_vec(),
            envelopes: vec![producer],
        };
        let mut issued = original.clone();
        issued
            .envelopes
            .push(envelope(grant.executor.clone(), grant.controller.clone()));
        (grant, original, issued)
    }

    #[test]
    fn appended_controller_preserves_producer_and_retry_result() {
        let (grant, original, issued) = fixture();
        let saved = validate_result(&original, &issued, &grant).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].recipient, grant.controller);
        assert_eq!(issued.envelopes[0], original.envelopes[0]);
        assert_eq!(validate_result(&original, &issued, &grant).unwrap(), saved);
    }

    #[test]
    fn wrong_controller_or_changed_ciphertext_is_refused() {
        let (grant, original, mut issued) = fixture();
        issued.envelopes[1].recipient = machine(3);
        assert!(validate_result(&original, &issued, &grant).is_err());
        let (_, original, mut issued) = fixture();
        issued.ciphertext.push(1);
        assert!(validate_result(&original, &issued, &grant).is_err());
    }

    #[test]
    fn only_the_executor_with_an_admitted_controller_can_issue() {
        let (grant, _, _) = fixture();
        let mut status = MachineStatus {
            inventory: MachineInventory {
                local: MachineRecord {
                    machine_key: grant.executor.to_string(),
                    name: "executor".into(),
                },
            },
            transport_identity: grant.executor.clone(),
            peers: PeerAvailability {
                admitted_remote_machines: vec![grant.controller.to_string()],
                online: OnlineState::Unavailable,
            },
        };
        assert!(check_status(&status, &grant).is_ok());
        status.peers.admitted_remote_machines.clear();
        assert!(check_status(&status, &grant).is_err());
        status
            .peers
            .admitted_remote_machines
            .push(grant.controller.to_string());
        status.transport_identity = machine(3);
        assert!(check_status(&status, &grant).is_err());
    }

    #[tokio::test]
    async fn revoked_between_authorization_and_insert_cannot_persist_a_wrap() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let controller = machine(1);
        let executor = machine(2);
        let controller_json = serde_json::to_string(&controller).unwrap();
        let executor_json = serde_json::to_string(&executor).unwrap();
        let manifest =
            serde_json::json!({"project_id": "project", "controller": controller, "executor": executor}).to_string();
        connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, publication_descriptor_json, captured_project_id) VALUES ('execution', 'flow', 'record', 1, 'done', 'descriptor', 'project')", ()).await.unwrap();
        connection.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES ('grant', ?1, 'running', ?2)", (manifest.as_str(), "\"execution\"")).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT record_read_revoked FROM project_delegations WHERE id = 'grant'",
                (),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
        drop(rows);
        connection
            .execute(
                "UPDATE project_delegations SET record_read_revoked = 1 WHERE id = 'grant'",
                (),
            )
            .await
            .unwrap();
        let changed = connection
            .execute(
                INSERT,
                (
                    "execution",
                    machine(1).to_string(),
                    "descriptor",
                    "[]",
                    "\"execution\"",
                    "project",
                    controller_json,
                    executor_json,
                    machine(1).to_string(),
                    machine(2).to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(changed, 0);
        let mut rows = connection
            .query("SELECT COUNT(*) FROM job_record_recipients", ())
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    }

    #[tokio::test]
    async fn removed_between_check_and_insert_cannot_persist_a_wrap() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let controller = machine(1);
        let executor = machine(2);
        check_machine(dir.path(), &controller).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let manifest =
            serde_json::json!({"project_id": "project", "controller": controller, "executor": executor}).to_string();
        connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, publication_descriptor_json, captured_project_id) VALUES ('execution', 'flow', 'record', 1, 'done', 'descriptor', 'project')", ()).await.unwrap();
        connection.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES ('grant', ?1, 'running', ?2)", (manifest, "\"execution\"")).await.unwrap();
        crate::project::delegation::mark_machine_removed(
            dir.path(),
            aves::coordination::MachineId([1; 32]),
            Some(&controller),
        )
        .await
        .unwrap();
        let changed = connection
            .execute(
                INSERT,
                (
                    "execution",
                    controller.to_string(),
                    "descriptor",
                    "[]",
                    "\"execution\"",
                    "project",
                    serde_json::to_string(&controller).unwrap(),
                    serde_json::to_string(&executor).unwrap(),
                    controller.to_string(),
                    executor.to_string(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(changed, 0);
    }

    #[tokio::test]
    async fn coverage_remains_pending_until_wrap_exists_and_resumes_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let controller = machine(1);
        let controller_key = controller.to_string();
        let controller_json = serde_json::to_string(&controller).unwrap();
        let manifest =
            serde_json::json!({"project_id": "project", "controller": controller, "executor": machine(2)}).to_string();
        connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, captured_project_id) VALUES ('execution', 'flow', 'record', 1, 'done', 'project')", ()).await.unwrap();
        connection.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES ('grant', ?1, 'landed', ?2)", (manifest.as_str(), "\"execution\"")).await.unwrap();
        let mut candidates = connection
            .query(COVERAGE_CANDIDATES, (controller_json.as_str(),))
            .await
            .unwrap();
        assert_eq!(
            candidates
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "execution"
        );
        drop(candidates);
        for _ in 0..2 {
            connection
                .execute(COVERAGE_PENDING, ("execution", controller_key.as_str()))
                .await
                .unwrap();
            assert_eq!(
                connection
                    .execute(COVERAGE_ISSUED, ("execution", controller_key.as_str()))
                    .await
                    .unwrap(),
                0
            );
        }
        let mut rows = connection
            .query(COVERAGE_GET, ("execution", controller_key.as_str()))
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
        drop(rows);
        connection
            .execute(
                "INSERT INTO job_record_recipients VALUES (?1, ?2, 'descriptor', '[]')",
                ("execution", controller_key.as_str()),
            )
            .await
            .unwrap();
        connection
            .execute(COVERAGE_ISSUED, ("execution", controller_key.as_str()))
            .await
            .unwrap();
        let mut rows = connection
            .query(COVERAGE_GET, ("execution", controller_key.as_str()))
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    }
}
