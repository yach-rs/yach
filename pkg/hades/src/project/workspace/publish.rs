use std::fs::{self, File};
use std::future::Future;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{
    EncryptContentInput, ImportContentInput, dispatch_encrypt_content, dispatch_import_content,
};
use aves::machine::{ContentEnvelope, ContentRoot, EncryptedContent, MachineError};
use serde::{Deserialize, Serialize};

use super::{WorkspaceError, YachWorkspaceHook};

const PREPARED_SCHEMA_VERSION: u32 = 1;
const PREPARED_SUFFIX: &str = "prepared.json";
const RECORD_TAG_PREFIX: &str = "yach-record-";

/// Publication result: the immutable ciphertext root, with signed recipient envelopes kept apart from it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PublishedRecord {
    pub(crate) root: ContentRoot,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) format_version: u32,
    pub(crate) envelopes: Vec<ContentEnvelope>,
}

/// Machine content operations used by publication. The bus adapter is the production implementation.
pub(crate) trait ContentMachine: Sync {
    fn encrypt(
        &self,
        execution_id: String,
        format_version: u32,
        plaintext: Vec<u8>,
        recipients: Vec<MachineIssuerId>,
    ) -> impl Future<Output = Result<EncryptedContent, MachineError>> + Send;

    fn import(&self, tag: String, bytes: Vec<u8>) -> impl Future<Output = Result<ContentRoot, MachineError>> + Send;
}

struct BusContentMachine<'a> {
    context: &'a BusRpcContext,
}

impl ContentMachine for BusContentMachine<'_> {
    async fn encrypt(
        &self,
        execution_id: String,
        format_version: u32,
        plaintext: Vec<u8>,
        recipients: Vec<MachineIssuerId>,
    ) -> Result<EncryptedContent, MachineError> {
        let output = dispatch_encrypt_content(
            self.context,
            EncryptContentInput {
                execution_id,
                format_version,
                plaintext,
                recipients,
            },
        )
        .await?;
        Ok(output.content)
    }

    async fn import(&self, tag: String, bytes: Vec<u8>) -> Result<ContentRoot, MachineError> {
        let output = dispatch_import_content(self.context, ImportContentInput { tag, bytes }).await?;
        Ok(output.root)
    }
}

/// Publishes one owned Parquet record: encrypt once, persist the complete ciphertext, then import only the ciphertext.
pub(crate) async fn publish_prepared_record(
    config_dir: &Path,
    context: &BusRpcContext,
    execution_id: FlowExecutionId,
    format_version: u32,
    parquet_path: &Path,
    recipients: Vec<MachineIssuerId>,
) -> Result<PublishedRecord, WorkspaceError> {
    publish_with(
        &BusContentMachine { context },
        config_dir,
        execution_id,
        format_version,
        parquet_path,
        recipients,
    )
    .await
}

/// Encrypts and imports the reduced artifact associated with a reserved change.
pub(in crate::project) async fn publish_collaborator_archive(
    config_dir: &Path,
    context: &BusRpcContext,
    change_id: uuid::Uuid,
    format_version: u32,
    recipients: Vec<MachineIssuerId>,
) -> Result<PublishedRecord, WorkspaceError> {
    let path = config_dir
        .join("collaborator_changes")
        .join([change_id.to_string().as_str(), ".parquet"].concat());
    let metadata = fs::symlink_metadata(&path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.clone(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    prepare_and_import(
        &BusContentMachine { context },
        FlowExecutionId(change_id),
        format_version,
        &path,
        recipients,
    )
    .await
}

impl YachWorkspaceHook {
    /// Prepare a received review using the same create-only encrypted sidecar as collaborator changes.
    pub(in crate::project) async fn publish_received_review(
        &self,
        context: &BusRpcContext,
        change_id: uuid::Uuid,
        format_version: u32,
        plaintext: &[u8],
        recipient: MachineIssuerId,
    ) -> Result<PublishedRecord, WorkspaceError> {
        let directory = self.config_dir().join("collaborator_changes");
        fs::create_dir_all(&directory).map_err(|source| WorkspaceError::WorkspaceIo {
            path: directory.clone(),
            source,
        })?;
        let path = directory.join(["received-review-", change_id.to_string().as_str(), ".parquet"].concat());
        let execution_id = FlowExecutionId(change_id);
        let recipients = vec![recipient];
        let identity = PreparedIdentity::new(execution_id, format_version, plaintext, &recipients);
        let sidecar = path.with_extension(PREPARED_SUFFIX);
        if let Some(content) = read_prepared_async(sidecar, identity).await? {
            let hash = *blake3::hash(&content.ciphertext).as_bytes();
            let root = BusContentMachine { context }
                .import(record_tag(execution_id), content.ciphertext)
                .await
                .map_err(machine_error)?;
            if !matches!(&root, ContentRoot::Raw(value) if value.as_bytes() == &hash) {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(source) => return Err(WorkspaceError::WorkspaceIo { path, source }),
            }
            return Ok(PublishedRecord {
                root,
                execution_id,
                format_version,
                envelopes: content.envelopes,
            });
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(source) = file.write_all(plaintext).and_then(|()| file.sync_all()) {
                    let _ = fs::remove_file(&path);
                    return Err(WorkspaceError::WorkspaceIo { path, source });
                }
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(&path).map_err(|source| WorkspaceError::WorkspaceIo {
                    path: path.clone(),
                    source,
                })?;
                if !metadata.file_type().is_file() {
                    return Err(WorkspaceError::JobRecordPathInvalid);
                }
                let existing = fs::read(&path).map_err(|source| WorkspaceError::WorkspaceIo {
                    path: path.clone(),
                    source,
                })?;
                if existing != plaintext {
                    return Err(WorkspaceError::PublishPreparedMismatch);
                }
            }
            Err(source) => return Err(WorkspaceError::WorkspaceIo { path, source }),
        }
        let published = prepare_and_import(
            &BusContentMachine { context },
            execution_id,
            format_version,
            &path,
            recipients,
        )
        .await?;
        fs::remove_file(&path).map_err(|source| WorkspaceError::WorkspaceIo { path, source })?;
        Ok(published)
    }
}

async fn publish_with<M: ContentMachine>(
    machine: &M,
    config_dir: &Path,
    execution_id: FlowExecutionId,
    format_version: u32,
    parquet_path: &Path,
    recipients: Vec<MachineIssuerId>,
) -> Result<PublishedRecord, WorkspaceError> {
    if parquet_path.parent() != Some(config_dir.join("job_records").as_path()) {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    prepare_and_import(machine, execution_id, format_version, parquet_path, recipients).await
}

/// Encrypts a private archive once and reuses its durable ciphertext on retry.
pub(in crate::project) async fn publish_private_archive(
    config_dir: &Path,
    context: &BusRpcContext,
    ticket_id: &str,
    change_id: uuid::Uuid,
    format_version: u32,
    recipient: MachineIssuerId,
) -> Result<PublishedRecord, WorkspaceError> {
    let mut parts = Path::new(ticket_id).components();
    if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    let path = config_dir
        .join("ticket_archives")
        .join([ticket_id, ".parquet"].concat());
    let metadata = fs::symlink_metadata(&path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.clone(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    prepare_and_import(
        &BusContentMachine { context },
        FlowExecutionId(change_id),
        format_version,
        &path,
        vec![recipient],
    )
    .await
}

async fn prepare_and_import<M: ContentMachine>(
    machine: &M,
    execution_id: FlowExecutionId,
    format_version: u32,
    parquet_path: &Path,
    recipients: Vec<MachineIssuerId>,
) -> Result<PublishedRecord, WorkspaceError> {
    let plaintext = read_plaintext(parquet_path.to_path_buf()).await?;
    let sidecar = parquet_path.with_extension(PREPARED_SUFFIX);
    let identity = PreparedIdentity::new(execution_id, format_version, &plaintext, &recipients);
    let content = match read_prepared_async(sidecar.clone(), identity.clone()).await? {
        Some(content) => content,
        None => {
            let content = machine
                .encrypt(execution_id.to_string(), format_version, plaintext, recipients)
                .await
                .map_err(machine_error)?;
            let file = PreparedFile::new(identity.clone(), content);
            verify(&file, &identity)?;
            save_prepared(sidecar.clone(), file).await?;
            // Reload so the reused sidecar, not this process's copy, is the one imported.
            read_prepared_async(sidecar, identity)
                .await?
                .ok_or(WorkspaceError::PublishPreparedInvalid)?
        }
    };
    let tag = record_tag(execution_id);
    let expected_hash = *blake3::hash(&content.ciphertext).as_bytes();
    let root = machine
        .import(tag, content.ciphertext)
        .await
        .map_err(machine_error)?;
    if !matches!(&root, ContentRoot::Raw(hash) if hash.as_bytes() == &expected_hash) {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    Ok(PublishedRecord {
        root,
        execution_id,
        format_version,
        envelopes: content.envelopes,
    })
}

pub(super) fn record_tag(execution_id: FlowExecutionId) -> String {
    [RECORD_TAG_PREFIX, execution_id.to_string().as_str()].concat()
}

fn machine_error(error: MachineError) -> WorkspaceError {
    WorkspaceError::PublishMachine(Box::new(error))
}

/// Identity of the plaintext and request that a prepared payload is valid for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct PreparedIdentity {
    execution_id: String,
    format_version: u32,
    plaintext_hash: [u8; 32],
    recipients: Vec<MachineIssuerId>,
}

impl PreparedIdentity {
    fn new(
        execution_id: FlowExecutionId,
        format_version: u32,
        plaintext: &[u8],
        recipients: &[MachineIssuerId],
    ) -> Self {
        Self {
            execution_id: execution_id.to_string(),
            format_version,
            plaintext_hash: *blake3::hash(plaintext).as_bytes(),
            recipients: recipients.to_vec(),
        }
    }
}

/// Sidecar file: the complete encrypted payload plus the hash that detects corruption.
#[derive(Serialize, Deserialize)]
struct PreparedFile {
    schema_version: u32,
    identity: PreparedIdentity,
    ciphertext_hash: [u8; 32],
    content: EncryptedContent,
}

impl PreparedFile {
    fn new(identity: PreparedIdentity, content: EncryptedContent) -> Self {
        Self {
            schema_version: PREPARED_SCHEMA_VERSION,
            ciphertext_hash: *blake3::hash(&content.ciphertext).as_bytes(),
            identity,
            content,
        }
    }
}

/// Refuses a sidecar whose schema, identity, or ciphertext hash does not verify. Never repairs or re-encrypts.
fn verify(file: &PreparedFile, expected: &PreparedIdentity) -> Result<(), WorkspaceError> {
    if file.schema_version != PREPARED_SCHEMA_VERSION {
        return Err(WorkspaceError::PublishPreparedInvalid);
    }
    if file.identity != *expected
        || file.content.execution_id != expected.execution_id
        || file.content.format_version != expected.format_version
    {
        return Err(WorkspaceError::PublishPreparedMismatch);
    }
    if *blake3::hash(&file.content.ciphertext).as_bytes() != file.ciphertext_hash {
        return Err(WorkspaceError::PublishPreparedInvalid);
    }
    Ok(())
}

async fn read_prepared_async(
    path: PathBuf,
    expected: PreparedIdentity,
) -> Result<Option<EncryptedContent>, WorkspaceError> {
    tokio::task::spawn_blocking(move || read_prepared(&path, &expected))
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
}

/// Returns `None` only when no sidecar exists; any other read or verification failure is an error.
fn read_prepared(path: &Path, expected: &PreparedIdentity) -> Result<Option<EncryptedContent>, WorkspaceError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let file: PreparedFile = serde_json::from_slice(&bytes).map_err(|_| WorkspaceError::PublishPreparedInvalid)?;
    verify(&file, expected)?;
    Ok(Some(file.content))
}

async fn save_prepared(path: PathBuf, file: PreparedFile) -> Result<(), WorkspaceError> {
    tokio::task::spawn_blocking(move || write_create_only(&path, &file))
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
}

/// Writes a temporary file, then hard-links it into place so an existing sidecar is never overwritten.
fn write_create_only(path: &Path, file: &PreparedFile) -> Result<(), WorkspaceError> {
    let bytes = serde_json::to_vec(file).map_err(|_| WorkspaceError::PublishPreparedInvalid)?;
    let parent = path.parent().ok_or(WorkspaceError::JobRecordPathInvalid)?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(WorkspaceError::JobRecordPathInvalid)?;
    let temporary = parent.join([".", filename, ".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
    let result = write_temporary(&temporary, &bytes)
        .and_then(|()| match fs::hard_link(&temporary, path) {
            Ok(()) => Ok(()),
            // Another writer won the create-only race; the caller verifies whichever sidecar is present.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        })
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        });
    let _ = fs::remove_file(&temporary);
    result?;
    let _ = File::open(parent).and_then(|directory| directory.sync_all());
    Ok(())
}

fn write_temporary(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut handle = File::create_new(path)?;
    handle.write_all(bytes)?;
    handle.sync_all()
}

async fn read_plaintext(path: PathBuf) -> Result<Vec<u8>, WorkspaceError> {
    tokio::task::spawn_blocking(move || fs::read(&path).map_err(|source| WorkspaceError::WorkspaceIo { path, source }))
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use aves::auth::MachineIssuerId;
    use aves::flow::FlowExecutionId;
    use aves::machine::{ContentRoot, EncryptedContent, MachineError};
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{ContentMachine, publish_with};
    use crate::project::workspace::WorkspaceError;

    #[derive(Default)]
    struct MockMachine {
        encrypts: Mutex<usize>,
        imports: Mutex<Vec<(String, Vec<u8>)>>,
        recipients: Mutex<Vec<Vec<MachineIssuerId>>>,
        fail_encrypt: bool,
    }

    impl ContentMachine for MockMachine {
        async fn encrypt(
            &self,
            execution_id: String,
            format_version: u32,
            plaintext: Vec<u8>,
            recipients: Vec<MachineIssuerId>,
        ) -> Result<EncryptedContent, MachineError> {
            *self.encrypts.lock().unwrap() += 1;
            self.recipients.lock().unwrap().push(recipients);
            if self.fail_encrypt {
                return Err(MachineError::ContentAuthentication);
            }
            Ok(EncryptedContent {
                execution_id,
                format_version,
                ciphertext: [b"cipher".as_slice(), plaintext.as_slice()].concat(),
                envelopes: Vec::new(),
            })
        }

        // The mock never returns a root, so every publication here ends at import with an error.
        async fn import(&self, tag: String, bytes: Vec<u8>) -> Result<ContentRoot, MachineError> {
            self.imports.lock().unwrap().push((tag, bytes));
            Err(MachineError::ContentUnavailable)
        }
    }

    fn fixture(config: &Path, execution: FlowExecutionId, bytes: &[u8]) -> PathBuf {
        let directory = config.join("job_records");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join([execution.to_string().as_str(), ".parquet"].concat());
        fs::write(&path, bytes).unwrap();
        path
    }

    fn sidecar(parquet: &Path) -> PathBuf {
        parquet.with_extension("prepared.json")
    }

    fn recipients() -> Vec<MachineIssuerId> {
        Vec::new()
    }

    #[tokio::test]
    async fn private_preparation_reuses_ciphertext_and_one_recipient() {
        let temp = TempDir::new().unwrap();
        let id = FlowExecutionId(Uuid::new_v4());
        let path = fixture(temp.path(), id, b"private archive");
        let machine = MockMachine::default();
        let owner = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        for _ in 0..2 {
            let _ = super::prepare_and_import(&machine, id, 1, &path, vec![owner.clone()]).await;
        }
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
        assert_eq!(*machine.recipients.lock().unwrap(), vec![vec![owner]]);
        let imports = machine.imports.lock().unwrap();
        assert_eq!(imports.len(), 2);
        assert_eq!(imports[0], imports[1]);
    }

    #[tokio::test]
    async fn first_publish_encrypts_persists_then_imports_ciphertext() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishMachine(_)));
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
        let imports = machine.imports.lock().unwrap();
        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].1, b"cipherplain".to_vec());
        assert!(imports[0].0.starts_with("yach-record-"));
        assert!(sidecar(&parquet).exists());
    }

    #[tokio::test]
    async fn retry_reuses_prepared_payload_without_reencrypting() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients()).await;
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients()).await;
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
        let imports = machine.imports.lock().unwrap();
        assert_eq!(imports.len(), 2);
        assert_eq!(imports[0], imports[1]);
    }

    #[tokio::test]
    async fn changed_recipient_is_refused_without_reencrypting_or_importing() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let first = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        let other = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[8; 32]).public());
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, vec![first]).await;
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, vec![other])
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishPreparedMismatch));
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
        assert_eq!(machine.imports.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn corrupt_sidecar_is_refused_and_never_reencrypted() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients()).await;
        fs::write(sidecar(&parquet), b"not json").unwrap();
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishPreparedInvalid));
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn changed_plaintext_is_refused_as_mismatch() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients()).await;
        fs::write(&parquet, b"other").unwrap();
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishPreparedMismatch));
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn tampered_ciphertext_is_refused_as_invalid() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine::default();
        let _ = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients()).await;
        let mut value: serde_json::Value = serde_json::from_slice(&fs::read(sidecar(&parquet)).unwrap()).unwrap();
        let first = value["content"]["ciphertext"][0].as_u64().unwrap();
        value["content"]["ciphertext"][0] = serde_json::json!(first ^ 1);
        fs::write(sidecar(&parquet), serde_json::to_vec(&value).unwrap()).unwrap();
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishPreparedInvalid));
        assert_eq!(*machine.encrypts.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn encrypt_failure_writes_no_sidecar_and_no_import() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let parquet = fixture(temp.path(), execution, b"plain");
        let machine = MockMachine {
            fail_encrypt: true,
            ..MockMachine::default()
        };
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::PublishMachine(_)));
        assert!(!sidecar(&parquet).exists());
        assert!(machine.imports.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn record_outside_job_records_is_refused() {
        let temp = TempDir::new().unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let elsewhere = temp.path().join("other");
        fs::create_dir_all(&elsewhere).unwrap();
        let parquet = elsewhere.join("record.parquet");
        fs::write(&parquet, b"plain").unwrap();
        let machine = MockMachine::default();
        let error = publish_with(&machine, temp.path(), execution, 1, &parquet, recipients())
            .await
            .unwrap_err();
        assert!(matches!(error, WorkspaceError::JobRecordPathInvalid));
        assert_eq!(*machine.encrypts.lock().unwrap(), 0);
    }
}
