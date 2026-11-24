use std::fs::{File, OpenOptions};
use std::io::BufReader;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use aves::bus::BusRpcContext;
use aves::machine::messages::{
    DecryptContentInput, FetchContentFromPeerInput, ReadContentInput, UnpinContentInput, dispatch_decrypt_content,
    dispatch_fetch_content_from_peer, dispatch_read_content, dispatch_unpin_content,
};
use aves::machine::{ContentHash, ContentPeer, ContentRoot, EncryptedContent, MachineError};
use gix::ObjectId;
use uuid::Uuid;

use super::serve::{PackRequest, generate_from, open_project};
use super::store::{
    RefPublication, ensure_supported_hash, open_or_init, publish_ref_create_only, store_path, validate_ref_name,
};
use super::{PublishedRepositoryPack, TransferError, git_error, io_at};

/// Upper bound on the bytes the pack ingest may allocate for one pack.
const INGEST_ALLOC_LIMIT_BYTES: usize = 256 * 1024 * 1024;
const PACK_LIMIT_BYTES: usize = 256 * 1024 * 1024;
static FETCH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Tree entry mode bits (`S_IFMT` class) as stored by Git.
const MODE_TYPE_MASK: u16 = 0o170000;
const MODE_REGULAR: u16 = 0o100000;
const MODE_SYMLINK: u16 = 0o120000;
const MODE_TREE: u16 = 0o040000;

/// A pack already received on this machine, with the commit it must complete.
#[derive(Clone, Debug)]
pub(crate) struct LocalPackIngest {
    /// The received pack file. The path is supplied by the caller and never searched for.
    pub(crate) pack_path: PathBuf,
    /// Commits the caller requested. Their full object closure must be present afterwards.
    pub(crate) wanted: Vec<ObjectId>,
    /// The commit the ref points at once verification succeeds. Must be one of `wanted`.
    pub(crate) target: ObjectId,
    /// The `yach/...` ref name to create, create-only.
    pub(crate) ref_name: String,
}

/// The verified result of a local pack ingest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransferOutcome {
    /// The commit the ref targets.
    pub(crate) target: ObjectId,
    /// Whether the ref was created or already equal.
    pub(crate) ref_publication: RefPublication,
}

/// Failures while obtaining and verifying an encrypted repository pack.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The descriptor does not match the frozen request or its ciphertext.
    #[error("The repository transfer descriptor is invalid or does not match the request")]
    DescriptorInvalid,
    /// Machine rejected or could not complete a content operation.
    #[error("The machine could not fetch or decrypt the repository transfer")]
    Machine(#[source] MachineError),
    /// Pin cleanup failed, retaining the deterministic retry identity.
    #[error("The repository transfer pin could not be released")]
    Cleanup {
        #[source]
        source: MachineError,
        prior: Option<Box<FetchError>>,
    },
    /// A materialized blob or pack exceeds the receiver limit.
    #[error("The repository transfer exceeds the receiver size limit")]
    TooLarge,
    /// The verified pack could not be ingested.
    #[error(transparent)]
    Transfer(#[from] TransferError),
}

/// Frozen peer transfer and independently requested destination.
pub(crate) struct FetchPackRequest {
    pub(crate) peer: ContentPeer,
    pub(crate) delegation_id: Uuid,
    pub(crate) transfer_id: Uuid,
    pub(crate) descriptor: PublishedRepositoryPack,
    pub(crate) wanted: Vec<ObjectId>,
    pub(crate) target: ObjectId,
    pub(crate) ref_name: String,
}

/// Fetches an admitted peer's ciphertext and publishes only the independently requested commit.
pub(crate) async fn fetch_from_peer(
    config_dir: &Path,
    context: &BusRpcContext,
    request: FetchPackRequest,
) -> Result<TransferOutcome, FetchError> {
    let context = context.clone();
    let config_dir = config_dir.to_owned();
    tokio::spawn(async move { fetch_from_peer_inner(&config_dir, &context, request).await })
        .await
        .map_err(TransferError::from)?
}

async fn fetch_from_peer_inner(
    config_dir: &Path,
    context: &BusRpcContext,
    request: FetchPackRequest,
) -> Result<TransferOutcome, FetchError> {
    let _guard = FETCH_LOCK.lock().await;
    validate_ref_name(&request.ref_name)?;
    if !request.wanted.contains(&request.target) {
        return Err(TransferError::TargetNotWanted(request.target).into());
    }
    let ContentRoot::Raw(hash) = request.descriptor.root else {
        return Err(FetchError::DescriptorInvalid);
    };
    if request.descriptor.delegation_id != request.delegation_id
        || request.descriptor.transfer_id != request.transfer_id
        || request.descriptor.format_version != 1
        || request.descriptor.envelopes.is_empty()
        || request
            .descriptor
            .envelopes
            .iter()
            .any(|envelope| envelope.ciphertext_hash != ContentHash(hash))
    {
        return Err(FetchError::DescriptorInvalid);
    }
    let tag = [
        "yach-pack-recv-",
        &request.delegation_id.to_string(),
        "-",
        &request.transfer_id.to_string(),
    ]
    .concat();
    let scratch = config_dir
        .join("transfer")
        .join("incoming")
        .join([tag.as_str(), ".pack"].concat());
    let cleanup_path = scratch.clone();
    tokio::task::spawn_blocking(move || remove_scratch(&cleanup_path))
        .await
        .map_err(TransferError::from)??;
    let result = fetch_content(context, request, &tag, scratch, store_path(config_dir)).await;
    match dispatch_unpin_content(context, UnpinContentInput { tag }).await {
        Ok(_) => result,
        Err(source) => Err(FetchError::Cleanup {
            source,
            prior: result.err().map(Box::new),
        }),
    }
}

async fn fetch_content(
    context: &BusRpcContext,
    request: FetchPackRequest,
    tag: &str,
    scratch: PathBuf,
    store: PathBuf,
) -> Result<TransferOutcome, FetchError> {
    let FetchPackRequest {
        peer,
        delegation_id,
        transfer_id,
        descriptor,
        wanted,
        target,
        ref_name,
    } = request;
    let ContentRoot::Raw(hash) = descriptor.root else {
        return Err(FetchError::DescriptorInvalid);
    };
    let fetched = dispatch_fetch_content_from_peer(
        context,
        FetchContentFromPeerInput {
            peer,
            tag: tag.to_owned(),
            root: descriptor.root,
        },
    )
    .await
    .map_err(FetchError::Machine)?;
    if fetched.root != descriptor.root {
        return Err(FetchError::DescriptorInvalid);
    }
    let ciphertext = dispatch_read_content(
        context,
        ReadContentInput {
            hash: ContentHash(hash),
        },
    )
    .await
    .map_err(FetchError::Machine)?
    .bytes;
    if ciphertext.len() > PACK_LIMIT_BYTES {
        return Err(FetchError::TooLarge);
    }
    if blake3::hash(&ciphertext).as_bytes() != hash.as_bytes() {
        return Err(FetchError::DescriptorInvalid);
    }
    let execution_id = ["yach-pack/", &delegation_id.to_string(), "/", &transfer_id.to_string()].concat();
    let content = EncryptedContent {
        execution_id,
        format_version: 1,
        ciphertext,
        envelopes: descriptor.envelopes,
    };
    let plaintext = zeroize::Zeroizing::new(
        dispatch_decrypt_content(context, DecryptContentInput { content })
            .await
            .map_err(FetchError::Machine)?
            .plaintext,
    );
    if plaintext.len() > PACK_LIMIT_BYTES {
        return Err(FetchError::TooLarge);
    }
    tokio::task::spawn_blocking(move || ingest_scratch(&store, &scratch, &plaintext, wanted, target, ref_name))
        .await
        .map_err(TransferError::from)?
        .map_err(FetchError::from)
}

fn remove_scratch(path: &Path) -> Result<(), TransferError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_at(path)(error)),
    }
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = remove_scratch(&self.0);
    }
}

fn ingest_scratch(
    store: &Path,
    path: &Path,
    plaintext: &[u8],
    wanted: Vec<ObjectId>,
    target: ObjectId,
    ref_name: String,
) -> Result<TransferOutcome, TransferError> {
    let directory = path.parent().expect("scratch path has a parent");
    std::fs::create_dir_all(directory).map_err(io_at(directory))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(io_at(path))?;
    let _scratch = Scratch(path.to_owned());
    file.write_all(plaintext).map_err(io_at(path))?;
    drop(file);
    let result = ingest_blocking(
        store,
        LocalPackIngest {
            pack_path: path.to_owned(),
            wanted,
            target,
            ref_name,
        },
    );
    remove_scratch(path)?;
    result
}

pub(super) fn ingest_blocking(store: &Path, request: LocalPackIngest) -> Result<TransferOutcome, TransferError> {
    validate_ref_name(&request.ref_name)?;
    if !request.wanted.contains(&request.target) {
        return Err(TransferError::TargetNotWanted(request.target));
    }
    let hash = {
        let repo = open_or_init(store)?;
        ensure_supported_hash(&repo)?
    };
    ingest_objects(
        store,
        &store.join("objects"),
        hash,
        &request.pack_path,
        &request.wanted,
        false,
    )?;

    let mut repo = gix::open(store).map_err(git_error)?;
    let ref_publication = publish_ref_create_only(&mut repo, &request.ref_name, request.target)?;
    Ok(TransferOutcome {
        target: request.target,
        ref_publication,
    })
}

/// Imports a frozen transfer-store commit into an existing project without publishing a ref.
pub(in crate::project) fn import_commit(store: &Path, commit: ObjectId, project: &Path) -> Result<(), TransferError> {
    let repo = open_project(project)?;
    let hash = ensure_supported_hash(&repo)?;
    let objects = repo.git_dir().join("objects");
    let serve = store
        .parent()
        .ok_or(TransferError::PreparedInvalid)?
        .join("serve");
    let pack = generate_from(
        store,
        &PackRequest {
            wants: vec![commit],
            haves: Vec::new(),
        },
        &serve,
        true,
    )?;
    let _scratch = Scratch(pack.path.clone());
    let result = ingest_objects(project, &objects, hash, &pack.path, &[commit], true);
    remove_scratch(&pack.path)?;
    result
}

/// Writes and verifies a complete pack in an object database without publishing a ref.
fn ingest_objects(
    root: &Path,
    objects: &Path,
    hash: gix::hash::Kind,
    pack_path: &Path,
    wanted: &[ObjectId],
    project: bool,
) -> Result<(), TransferError> {
    let pack_dir = objects.join("pack");
    std::fs::create_dir_all(&pack_dir).map_err(io_at(&pack_dir))?;

    let file = File::open(pack_path).map_err(io_at(pack_path))?;
    let mut input = BufReader::new(file);
    let interrupt = AtomicBool::new(false);
    let mut progress = gix::progress::Discard;
    let options = gix::odb::pack::bundle::write::Options {
        alloc_limit_bytes: Some(INGEST_ALLOC_LIMIT_BYTES),
        ..Default::default()
    };
    // No thin-pack base lookup: a ref-delta whose base is outside the received pack fails the ingest.
    let outcome = gix::odb::pack::Bundle::write_to_directory(
        &mut input,
        Some(&pack_dir),
        &mut progress,
        &interrupt,
        None::<gix::odb::Handle>,
        hash,
        options,
    )
    .map_err(git_error)?;

    // `keep_path` is `Some` only when this call persisted the pack data (see gix-pack
    // `write_data_iter_to_stream`: the `.keep` file is created just before the data is moved
    // into place, and not when the data file already existed). A pre-existing pack is never
    // deleted by this function.
    let created = outcome.keep_path.is_some();
    let verified = if project {
        open_project(root)
    } else {
        gix::open(root).map_err(git_error)
    }
    .and_then(|repo| verify_closure(&repo, wanted));
    if let Err(error) = verified {
        if created {
            discard_created_pack(&outcome);
        }
        return Err(error);
    }
    if let Some(keep) = &outcome.keep_path {
        std::fs::remove_file(keep).map_err(io_at(keep))?;
    }

    Ok(())
}

/// Removes the pack, index and keep files that this ingest call created, after a failed verification.
fn discard_created_pack(outcome: &gix::odb::pack::bundle::write::Outcome) {
    for path in [&outcome.keep_path, &outcome.data_path, &outcome.index_path]
        .into_iter()
        .flatten()
    {
        // Best effort: a failed cleanup leaves no ref behind, and the next ingest rewrites by content hash.
        let _ = std::fs::remove_file(path);
    }
}

enum Pending {
    Commit(ObjectId),
    Tree(ObjectId),
    Blob(ObjectId),
}

/// Walks every wanted commit's parents, trees and blobs from the store contents, failing on any
/// missing object or object of the wrong kind. Nothing is trusted from the transfer request.
fn verify_closure(repo: &gix::Repository, wanted: &[ObjectId]) -> Result<(), TransferError> {
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<Pending> = wanted.iter().map(|id| Pending::Commit(*id)).collect();
    while let Some(item) = stack.pop() {
        match item {
            Pending::Commit(id) => {
                if !seen.insert(id) {
                    continue;
                }
                let commit = repo
                    .find_commit(id)
                    .map_err(|_| TransferError::ObjectMissing(id))?;
                let tree = commit.tree_id().map_err(git_error)?.detach();
                let parents: Vec<ObjectId> = commit.parent_ids().map(|parent| parent.detach()).collect();
                stack.push(Pending::Tree(tree));
                stack.extend(parents.into_iter().map(Pending::Commit));
            }
            Pending::Tree(id) => {
                if !seen.insert(id) {
                    continue;
                }
                let tree = repo
                    .find_tree(id)
                    .map_err(|_| TransferError::ObjectMissing(id))?;
                for entry in tree.iter() {
                    let entry = entry.map_err(git_error)?;
                    let mode = entry.mode().value();
                    let oid = entry.oid().to_owned();
                    match mode & MODE_TYPE_MASK {
                        MODE_TREE => stack.push(Pending::Tree(oid)),
                        MODE_REGULAR | MODE_SYMLINK => stack.push(Pending::Blob(oid)),
                        // Gitlinks (submodule commits) live in another repository and are not walked.
                        _ => {}
                    }
                }
            }
            Pending::Blob(id) => {
                if !seen.insert(id) {
                    continue;
                }
                let object = repo
                    .find_object(id)
                    .map_err(|_| TransferError::ObjectMissing(id))?;
                object
                    .try_into_blob()
                    .map_err(|_| TransferError::ObjectKind(id))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::serve::{PackRequest, generate_from};
    use super::*;
    use aves::auth::{Jwt, MachineIssuerId};
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{ContentEnvelope, MachineDomain};
    use aves::utils::test_support::MockBus;
    use std::time::Duration;

    fn fixture_store() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("git");
        (dir, store)
    }

    fn signature() -> gix::actor::SignatureRef<'static> {
        gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        }
    }

    fn absent(byte: u8) -> ObjectId {
        ObjectId::from_hex(&[byte; 40]).unwrap()
    }

    fn descriptor(ciphertext: &[u8], delegation_id: Uuid, transfer_id: Uuid) -> (ContentPeer, PublishedRepositoryPack) {
        let key = iroh::SecretKey::from_bytes(&[7; 32]).public();
        let issuer = MachineIssuerId::from(key);
        let hash = blake3::hash(ciphertext)
            .to_hex()
            .to_string()
            .parse()
            .unwrap();
        (
            ContentPeer(key),
            PublishedRepositoryPack {
                delegation_id,
                transfer_id,
                root: ContentRoot::Raw(hash),
                format_version: 1,
                envelopes: vec![ContentEnvelope {
                    signer: issuer.clone(),
                    recipient: issuer,
                    ciphertext_hash: ContentHash(hash),
                    encapsulated_key: [0; 32],
                    wrapped_key: vec![0; 48],
                    signature: [0; 64],
                }],
            },
        )
    }

    #[derive(Clone, Copy)]
    enum Failure {
        None,
        Fetch,
        Read,
        Decrypt,
        Cleanup,
        BadHash,
    }

    async fn receiver_fixture(failure: Failure, malformed: bool, occupied: bool, missing: bool) {
        let project = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let tree = repo
            .write_object(gix::objs::Tree::default())
            .unwrap()
            .detach();
        let commit = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/one",
                "one",
                tree,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        let other = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/two",
                "two",
                tree,
                std::iter::once(commit),
            )
            .unwrap()
            .detach();
        drop(repo);
        let generated = generate_from(
            project.path(),
            &PackRequest {
                wants: vec![other],
                haves: Vec::new(),
            },
            &project.path().join("serve"),
            false,
        )
        .unwrap();
        let pack = if malformed {
            b"not a pack".to_vec()
        } else {
            std::fs::read(&generated.path).unwrap()
        };
        let config = tempfile::tempdir().unwrap();
        if occupied {
            let mut store = open_or_init(&store_path(config.path())).unwrap();
            let empty = ObjectId::empty_tree(store.object_hash());
            let existing = store
                .commit_as(
                    signature(),
                    signature(),
                    "refs/heads/existing",
                    "existing",
                    empty,
                    std::iter::empty::<ObjectId>(),
                )
                .unwrap()
                .detach();
            publish_ref_create_only(&mut store, "yach/fixture/remote", existing).unwrap();
        }
        let delegation = Uuid::new_v4();
        let transfer = Uuid::new_v4();
        let ciphertext = b"ciphertext fixture".to_vec();
        let (peer, published) = descriptor(&ciphertext, delegation, transfer);
        let root = published.root;
        let tag = ["yach-pack-recv-", &delegation.to_string(), "-", &transfer.to_string()].concat();
        let incoming = config.path().join("transfer/incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        std::fs::write(incoming.join([tag.as_str(), ".pack"].concat()), b"interrupted attempt").unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
        let path = config.path().to_owned();
        let expected_tag = tag.clone();
        let responder = tokio::spawn(async move {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(
                matches!(request.payload, MachineRequestPayload::FetchContentFromPeer { tag, root: actual, .. } if tag == expected_tag && actual == root)
            );
            let _ = request.reply_to.send(if matches!(failure, Failure::Fetch) {
                Err(MachineError::ContentConnectivityDisabled)
            } else {
                Ok(MachineResponse::ContentImported { root })
            });
            if !matches!(failure, Failure::Fetch) {
                let request = bus
                    .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                    .await;
                assert!(
                    matches!(request.payload, MachineRequestPayload::ReadContent { hash } if hash.0 == root.hash())
                );
                let bytes = if matches!(failure, Failure::BadHash) {
                    b"tampered".to_vec()
                } else {
                    ciphertext
                };
                let _ = request.reply_to.send(if matches!(failure, Failure::Read) {
                    Err(MachineError::ContentUnavailable)
                } else {
                    Ok(MachineResponse::ContentBytes { bytes })
                });
                if !matches!(failure, Failure::Read | Failure::BadHash) {
                    let request = bus
                        .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                        .await;
                    assert!(
                        matches!(request.payload, MachineRequestPayload::DecryptContent { content } if content.execution_id == ["yach-pack/", &delegation.to_string(), "/", &transfer.to_string()].concat() && content.format_version == 1)
                    );
                    let _ = request
                        .reply_to
                        .send(if matches!(failure, Failure::Decrypt) {
                            Err(MachineError::ContentAuthentication)
                        } else {
                            Ok(MachineResponse::ContentDecrypted { plaintext: pack })
                        });
                }
            }
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::UnpinContent { tag } if tag == expected_tag));
            if matches!(failure, Failure::None | Failure::Cleanup) && !malformed && !occupied && !missing {
                let repo = gix::open(store_path(&path)).unwrap();
                assert_eq!(
                    repo.find_reference("refs/heads/yach/fixture/remote")
                        .unwrap()
                        .try_id()
                        .unwrap()
                        .detach(),
                    other
                );
                assert!(verify_closure(&repo, &[other]).is_ok());
            }
            let _ = request
                .reply_to
                .send(if matches!(failure, Failure::Cleanup) {
                    Err(MachineError::ContentUnavailable)
                } else {
                    Ok(MachineResponse::Success)
                });
        });
        let wanted = if missing {
            vec![other, absent(b'3')]
        } else {
            vec![other]
        };
        let result = fetch_from_peer(
            config.path(),
            &context,
            FetchPackRequest {
                peer,
                delegation_id: delegation,
                transfer_id: transfer,
                descriptor: published,
                wanted,
                target: other,
                ref_name: "yach/fixture/remote".into(),
            },
        )
        .await;
        responder.await.unwrap();
        match failure {
            Failure::Cleanup => assert!(matches!(result, Err(FetchError::Cleanup { .. }))),
            Failure::BadHash => assert!(matches!(result, Err(FetchError::DescriptorInvalid))),
            Failure::Fetch | Failure::Read | Failure::Decrypt => assert!(matches!(result, Err(FetchError::Machine(_)))),
            Failure::None if malformed => assert!(matches!(result, Err(FetchError::Transfer(_)))),
            Failure::None if occupied => assert!(matches!(
                result,
                Err(FetchError::Transfer(TransferError::RefOccupied(_)))
            )),
            Failure::None if missing => assert!(matches!(
                result,
                Err(FetchError::Transfer(TransferError::ObjectMissing(_)))
            )),
            Failure::None => assert!(result.is_ok()),
        }
        assert!(
            !config
                .path()
                .join("transfer/incoming")
                .join([tag.as_str(), ".pack"].concat())
                .exists()
        );
    }

    #[tokio::test]
    async fn receiver_fetches_decrypts_verifies_and_unpins_after_ref() {
        receiver_fixture(Failure::None, false, false, false).await;
    }

    #[tokio::test]
    async fn receiver_unpins_after_failures_and_reports_cleanup_failure() {
        for failure in [
            Failure::Fetch,
            Failure::Read,
            Failure::Decrypt,
            Failure::BadHash,
            Failure::Cleanup,
        ] {
            receiver_fixture(failure, false, false, false).await;
        }
        receiver_fixture(Failure::None, true, false, false).await;
        receiver_fixture(Failure::None, false, true, false).await;
        receiver_fixture(Failure::None, false, false, true).await;
    }

    #[tokio::test]
    async fn receiver_rejects_descriptor_identity_and_version_before_fetch() {
        let config = tempfile::tempdir().unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
        let delegation = Uuid::new_v4();
        let transfer = Uuid::new_v4();
        let (peer, published) = descriptor(b"data", delegation, transfer);
        for change in 0..4 {
            let mut invalid = published.clone();
            match change {
                0 => invalid.delegation_id = Uuid::new_v4(),
                1 => invalid.transfer_id = Uuid::new_v4(),
                2 => invalid.format_version = 2,
                _ => {
                    invalid.envelopes[0].ciphertext_hash =
                        descriptor(b"other", delegation, transfer).1.envelopes[0].ciphertext_hash
                }
            }
            assert!(matches!(
                fetch_from_peer(
                    config.path(),
                    &context,
                    FetchPackRequest {
                        peer,
                        delegation_id: delegation,
                        transfer_id: transfer,
                        descriptor: invalid,
                        wanted: vec![absent(b'1')],
                        target: absent(b'1'),
                        ref_name: "yach/test/ref".into(),
                    }
                )
                .await,
                Err(FetchError::DescriptorInvalid)
            ));
        }
        bus.assert_no_request(Duration::from_millis(20)).await;
    }

    #[test]
    fn complete_closure_in_store_verifies() {
        let (_dir, store) = fixture_store();
        let repo = open_or_init(&store).unwrap();
        let tree = ObjectId::empty_tree(repo.object_hash());
        let commit = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-complete",
                "one",
                tree,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        assert!(verify_closure(&repo, &[commit]).is_ok());
    }

    #[test]
    fn missing_tree_is_rejected() {
        let (_dir, store) = fixture_store();
        let repo = open_or_init(&store).unwrap();
        let commit = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-tree",
                "one",
                absent(b'1'),
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        assert!(matches!(
            verify_closure(&repo, &[commit]),
            Err(TransferError::ObjectMissing(id)) if id == absent(b'1')
        ));
    }

    #[test]
    fn missing_parent_is_rejected_without_any_have_claim() {
        let (_dir, store) = fixture_store();
        let repo = open_or_init(&store).unwrap();
        let tree = ObjectId::empty_tree(repo.object_hash());
        let child = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-parent",
                "child",
                tree,
                std::iter::once(absent(b'2')),
            )
            .unwrap()
            .detach();
        assert!(matches!(
            verify_closure(&repo, &[child]),
            Err(TransferError::ObjectMissing(id)) if id == absent(b'2')
        ));
    }

    #[test]
    fn tree_entry_pointing_at_a_commit_is_rejected_as_wrong_kind() {
        let (_dir, store) = fixture_store();
        let repo = open_or_init(&store).unwrap();
        let empty = ObjectId::empty_tree(repo.object_hash());
        let commit = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-kind",
                "base",
                empty,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        let tree = gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Blob.into(),
                filename: "file".into(),
                oid: commit,
            }],
        };
        let tree_id = repo.write_object(&tree).unwrap().detach();
        let top = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-kind-top",
                "top",
                tree_id,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        assert!(matches!(
            verify_closure(&repo, &[top]),
            Err(TransferError::ObjectKind(id)) if id == commit
        ));
    }

    #[test]
    fn corrupt_pack_publishes_no_ref_and_leaves_no_pack_files() {
        let (dir, store) = fixture_store();
        let pack_path = dir.path().join("received.pack");
        std::fs::write(&pack_path, b"not a pack at all").unwrap();
        let request = LocalPackIngest {
            pack_path,
            wanted: vec![absent(b'3')],
            target: absent(b'3'),
            ref_name: "yach/fixture/corrupt".to_owned(),
        };
        assert!(ingest_blocking(&store, request).is_err());
        let pack_dir = store.join("objects").join("pack");
        assert_eq!(std::fs::read_dir(&pack_dir).unwrap().count(), 0);
        let repo = gix::open(&store).unwrap();
        assert!(
            repo.try_find_reference("refs/heads/yach/fixture/corrupt")
                .unwrap()
                .is_none()
        );
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for byte in data {
            a = (a + u32::from(*byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    /// A one-entry pack whose REF_DELTA base is `base`, stored with a zlib stored block and a valid
    /// SHA-1 trailer. Without the base in the pack or the store, the ingest must refuse it.
    fn ref_delta_pack(base: [u8; 20]) -> Vec<u8> {
        let delta: [u8; 6] = [0, 3, 0x03, b'a', b'b', b'c'];
        let mut pack = Vec::new();
        pack.extend_from_slice(b"PACK");
        pack.extend_from_slice(&2u32.to_be_bytes());
        pack.extend_from_slice(&1u32.to_be_bytes());
        pack.push((7 << 4) | delta.len() as u8);
        pack.extend_from_slice(&base);
        let len = delta.len() as u16;
        pack.extend_from_slice(&[0x78, 0x01, 0x01]);
        pack.extend_from_slice(&len.to_le_bytes());
        pack.extend_from_slice(&(!len).to_le_bytes());
        pack.extend_from_slice(&delta);
        pack.extend_from_slice(&adler32(&delta).to_be_bytes());
        let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha1);
        hasher.update(&pack);
        let digest = hasher.try_finalize().unwrap();
        pack.extend_from_slice(digest.as_slice());
        pack
    }

    #[test]
    fn generated_pack_round_trips_through_verified_ingest() {
        let project = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let blob = repo.write_blob(b"hello").unwrap().detach();
        let tree = repo
            .write_object(&gix::objs::Tree {
                entries: vec![gix::objs::tree::Entry {
                    mode: gix::objs::tree::EntryKind::Blob.into(),
                    filename: "hello.txt".into(),
                    oid: blob,
                }],
            })
            .unwrap()
            .detach();
        let commit = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/fixture-roundtrip",
                "one",
                tree,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        drop(repo);
        let request = PackRequest {
            wants: vec![commit],
            haves: Vec::new(),
        };
        let generated = generate_from(project.path(), &request, &project.path().join("serve"), false).unwrap();
        let (_dir, store) = fixture_store();
        let outcome = ingest_blocking(
            &store,
            LocalPackIngest {
                pack_path: generated.path.clone(),
                wanted: vec![commit],
                target: commit,
                ref_name: "yach/fixture/roundtrip".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(outcome.ref_publication, RefPublication::Created);
        let stored = gix::open(&store).unwrap();
        assert!(stored.find_object(blob).is_ok());
        assert!(verify_closure(&stored, &[commit]).is_ok());
    }

    #[test]
    fn thin_pack_without_its_external_base_is_refused() {
        let (dir, store) = fixture_store();
        let pack_path = dir.path().join("thin.pack");
        std::fs::write(&pack_path, ref_delta_pack([9; 20])).unwrap();
        let request = LocalPackIngest {
            pack_path,
            wanted: vec![absent(b'6')],
            target: absent(b'6'),
            ref_name: "yach/fixture/thin".to_owned(),
        };
        assert!(ingest_blocking(&store, request).is_err());
        assert_eq!(
            std::fs::read_dir(store.join("objects").join("pack"))
                .unwrap()
                .count(),
            0
        );
        let repo = gix::open(&store).unwrap();
        assert!(
            repo.try_find_reference("refs/heads/yach/fixture/thin")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn target_outside_wanted_is_rejected_before_any_write() {
        let (dir, store) = fixture_store();
        let request = LocalPackIngest {
            pack_path: dir.path().join("missing.pack"),
            wanted: vec![absent(b'4')],
            target: absent(b'5'),
            ref_name: "yach/fixture/target".to_owned(),
        };
        assert!(matches!(
            ingest_blocking(&store, request),
            Err(TransferError::TargetNotWanted(_))
        ));
    }
}
