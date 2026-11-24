//! Local pack generation for the receiver-initiated fetch. Wanted commits minus have boundaries are
//! expanded to their complete object closure and written as a non-thin pack to a Yach-owned temporary
//! file, encrypted and imported into Machine content storage for an authorized requester.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{
    EncryptContentInput, ImportContentInput, dispatch_encrypt_content, dispatch_import_content,
};
use aves::machine::{ContentRoot, EncryptedContent};
use gix::ObjectId;
use gix_pack::data::Version;
use gix_pack::data::output::bytes::FromEntriesIter;
use gix_pack::data::output::count::objects::ObjectExpansion;
use gix_pack::data::output::entry::iter_from_counts::{Mode, Options as EntryOptions};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::store::{ensure_supported_hash, store_path};
use super::{PublishedRepositoryPack, TransferError, git_error, io_at};
use crate::project::types::HandedOverProjectRoot;
use crate::project::workspace::supported_root;

/// Directory under the transfer store that holds generated pack temporaries.
const SERVE_DIR: &str = "serve";

/// The source is selected locally, never from a peer-supplied filesystem path.
pub(in crate::project) enum PackSource<'a> {
    HandedOver(&'a HandedOverProjectRoot),
    TransferStore,
}

/// Frozen identity and object boundaries of an authorized transfer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::project) struct PackIdentity {
    pub(in crate::project) delegation_id: Uuid,
    pub(in crate::project) transfer_id: Uuid,
    pub(in crate::project) recipient: MachineIssuerId,
    pub(in crate::project) wants: Vec<String>,
    pub(in crate::project) haves: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct PreparedPack {
    identity: PackIdentity,
    content: EncryptedContent,
    ciphertext_hash: [u8; 32],
}

/// Publishes an authorized transfer, reusing the create-only encrypted preparation on retry.
pub(in crate::project) async fn publish_pack(
    config_dir: &Path,
    context: &BusRpcContext,
    source: PackSource<'_>,
    identity: PackIdentity,
) -> Result<PublishedRepositoryPack, TransferError> {
    let delegation_id = identity.delegation_id;
    let transfer_id = identity.transfer_id;
    let directory = serve_dir(config_dir);
    let sidecar = directory.join(
        [
            delegation_id.to_string(),
            transfer_id.to_string(),
            "prepared.json".to_owned(),
        ]
        .join("-"),
    );
    let execution_id = ["yach-pack/", &delegation_id.to_string(), "/", &transfer_id.to_string()].concat();
    let existing_path = sidecar.clone();
    let expected = identity.clone();
    let mut prepared = tokio::task::spawn_blocking(move || read_prepared(&existing_path, &expected)).await??;
    if prepared.is_none() {
        let (root, transfer_store) = match source {
            PackSource::HandedOver(root) => (root.path().to_owned(), false),
            PackSource::TransferStore => (store_path(config_dir), true),
        };
        let directory = directory.clone();
        let request = identity.clone();
        let plaintext = tokio::task::spawn_blocking(move || {
            let parse = |values: &[String]| {
                values
                    .iter()
                    .map(|value| ObjectId::from_hex(value.as_bytes()).map_err(git_error))
                    .collect::<Result<Vec<_>, _>>()
            };
            let pack = generate_from(
                &root,
                &PackRequest {
                    wants: parse(&request.wants)?,
                    haves: parse(&request.haves)?,
                },
                &directory,
                transfer_store,
            )?;
            let bytes = std::fs::read(&pack.path).map_err(io_at(&pack.path));
            let _ = std::fs::remove_file(&pack.path);
            bytes
        })
        .await??;
        let content = dispatch_encrypt_content(
            context,
            EncryptContentInput {
                execution_id: execution_id.clone(),
                format_version: 1,
                plaintext,
                recipients: vec![identity.recipient.clone()],
            },
        )
        .await
        .map_err(TransferError::Machine)?
        .content;
        let file = PreparedPack {
            identity: identity.clone(),
            ciphertext_hash: *blake3::hash(&content.ciphertext).as_bytes(),
            content,
        };
        let write_path = sidecar.clone();
        tokio::task::spawn_blocking(move || save_prepared(&write_path, &file)).await??;
        let read_path = sidecar.clone();
        let expected = identity.clone();
        prepared = tokio::task::spawn_blocking(move || read_prepared(&read_path, &expected)).await??;
    }
    let content = prepared.ok_or(TransferError::PreparedInvalid)?;
    let expected_hash = *blake3::hash(&content.ciphertext).as_bytes();
    let tag = ["yach-pack-", &delegation_id.to_string(), "-", &transfer_id.to_string()].concat();
    let root = dispatch_import_content(
        context,
        ImportContentInput {
            tag,
            bytes: content.ciphertext,
        },
    )
    .await
    .map_err(TransferError::Machine)?
    .root;
    if !matches!(root, ContentRoot::Raw(hash) if hash.as_bytes() == &expected_hash) {
        return Err(TransferError::PreparedInvalid);
    }
    Ok(PublishedRepositoryPack {
        delegation_id,
        transfer_id,
        root,
        format_version: 1,
        envelopes: content.envelopes,
    })
}

fn read_prepared(path: &Path, identity: &PackIdentity) -> Result<Option<EncryptedContent>, TransferError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_at(path)(error)),
    };
    let file: PreparedPack = serde_json::from_slice(&bytes).map_err(|_| TransferError::PreparedInvalid)?;
    let execution_id = [
        "yach-pack/",
        &identity.delegation_id.to_string(),
        "/",
        &identity.transfer_id.to_string(),
    ]
    .concat();
    if file.identity != *identity
        || file.content.execution_id != execution_id
        || file.content.format_version != 1
        || *blake3::hash(&file.content.ciphertext).as_bytes() != file.ciphertext_hash
        || !file
            .content
            .envelopes
            .iter()
            .any(|envelope| envelope.recipient == identity.recipient)
        || file
            .content
            .envelopes
            .iter()
            .any(|envelope| envelope.ciphertext_hash.0.as_bytes() != &file.ciphertext_hash)
    {
        return Err(TransferError::PreparedInvalid);
    }
    Ok(Some(file.content))
}

fn save_prepared(path: &Path, file: &PreparedPack) -> Result<(), TransferError> {
    let directory = path.parent().ok_or(TransferError::PreparedInvalid)?;
    std::fs::create_dir_all(directory).map_err(io_at(directory))?;
    let bytes = serde_json::to_vec(file).map_err(|_| TransferError::PreparedInvalid)?;
    let temporary = directory.join([".", &Uuid::new_v4().to_string(), ".tmp"].concat());
    let result = (|| {
        let mut handle = File::create_new(&temporary)?;
        handle.write_all(&bytes)?;
        handle.sync_all()?;
        match std::fs::hard_link(&temporary, path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    })();
    let _ = std::fs::remove_file(&temporary);
    result.map_err(io_at(path))?;
    File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(io_at(directory))
}

/// Wanted and have-boundary commits for one pack generation request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PackRequest {
    /// Commits the receiver wants.
    pub(crate) wants: Vec<ObjectId>,
    /// Commits the receiver already has; history reachable from these is excluded.
    pub(crate) haves: Vec<ObjectId>,
}

/// A complete pack written to a Yach-owned temporary file.
#[derive(Debug)]
pub(crate) struct GeneratedPack {
    /// Path of the pack file under the serve directory. The caller removes it after streaming.
    pub(crate) path: PathBuf,
}

/// Returns the directory for generated pack temporaries, derived from the configuration directory.
pub(crate) fn serve_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("transfer").join(SERVE_DIR)
}

pub(super) fn generate_from(
    root: &Path,
    request: &PackRequest,
    serve_dir: &Path,
    transfer_store: bool,
) -> Result<GeneratedPack, TransferError> {
    if request.wants.is_empty() {
        return Err(TransferError::EmptyWants);
    }
    let repo = if transfer_store {
        open_existing(root)?
    } else {
        open_project(root)?
    };
    if transfer_store
        && repo
            .config_snapshot()
            .plumbing()
            .sections_by_name("filter")
            .is_some()
    {
        return Err(TransferError::ServeFilterDriver);
    }
    let kind = ensure_supported_hash(&repo)?;
    for want in &request.wants {
        repo.find_commit(*want)
            .map_err(|_| TransferError::ObjectMissing(*want))?;
    }
    let mut haves = Vec::new();
    for &have in &request.haves {
        if repo.find_commit(have).is_err() {
            continue;
        }
        for &want in &request.wants {
            if repo
                .merge_base(have, want)
                .map_err(git_error)?
                .is_some_and(|base| base.detach() == have)
            {
                haves.push(have);
                break;
            }
        }
    }

    let commits = commit_closure(&repo, request.wants.clone(), haves)?;
    let mut db = repo.objects.clone().into_inner();
    db.prevent_pack_unload();
    let mut input = commits.into_iter().map(Ok);
    let (counts, _outcome) = gix_pack::data::output::count::objects_unthreaded(
        &db,
        &mut input,
        &gix::progress::Discard,
        &NEVER_INTERRUPT,
        ObjectExpansion::TreeContents,
    )
    .map_err(git_error)?;

    let object_count = u32::try_from(counts.len()).map_err(|_| TransferError::ServePackTooLarge)?;
    let entries = gix_pack::data::output::entry::iter_from_counts(
        counts,
        db,
        Box::new(gix::progress::Discard),
        EntryOptions {
            version: Version::V2,
            mode: Mode::PackCopyAndBaseObjects,
            allow_thin_pack: false,
            ..Default::default()
        },
    )
    .map_err(git_error)?
    .map(|batch| batch.map(|(_sequence, entries)| entries));

    std::fs::create_dir_all(serve_dir).map_err(io_at(serve_dir))?;
    let path = serve_dir.join([Uuid::new_v4().to_string(), ".pack".to_owned()].concat());
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(io_at(&path))?;

    let written = (|| -> Result<ObjectId, TransferError> {
        let mut writer = BufWriter::new(file);
        let mut bytes = FromEntriesIter::new(entries, &mut writer, object_count, Version::V2, kind);
        for step in bytes.by_ref() {
            step.map_err(git_error)?;
        }
        let digest = bytes.digest().ok_or(TransferError::ServeNoTrailer)?;
        drop(bytes);
        writer.flush().map_err(io_at(&path))?;
        writer.get_ref().sync_all().map_err(io_at(&path))?;
        Ok(digest)
    })();
    // A partial pack is never handed out: remove it on any write failure.
    match written {
        Ok(_) => {}
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
    }

    Ok(GeneratedPack { path })
}

/// Opens a handed-over project without following unsupported Git layouts or filters.
pub(super) fn open_project(root: &Path) -> Result<gix::Repository, TransferError> {
    if !supported_root(root) {
        return Err(TransferError::ServeLinkedLayout);
    }
    let repo = open_existing(root)?;
    if repo
        .config_snapshot()
        .plumbing()
        .sections_by_name("filter")
        .is_some()
    {
        return Err(TransferError::ServeFilterDriver);
    }
    Ok(repo)
}

/// Walks the wanted commits and stops at the have boundaries, returning the new commit ids.
fn commit_closure(
    repo: &gix::Repository,
    wants: Vec<ObjectId>,
    haves: Vec<ObjectId>,
) -> Result<Vec<ObjectId>, TransferError> {
    let walk = repo
        .rev_walk(wants)
        .with_hidden(haves)
        .all()
        .map_err(git_error)?;
    walk.map(|info| info.map(|info| info.id).map_err(git_error))
        .collect()
}

/// Opens the project's existing repository in isolated mode; never creates one.
fn open_existing(root: &Path) -> Result<gix::Repository, TransferError> {
    Ok(gix::open::Options::isolated()
        .open(root)
        .map_err(git_error)?
        .to_thread_local())
}

/// Interrupt flag for pack generation; the serve path never cancels mid-pack.
static NEVER_INTERRUPT: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_identity_is_create_only_and_mismatched_retry_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("prepared.json");
        let identity = PackIdentity {
            delegation_id: Uuid::new_v4(),
            transfer_id: Uuid::new_v4(),
            recipient: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public()),
            wants: vec!["first".to_owned()],
            haves: Vec::new(),
        };
        let execution_id = [
            "yach-pack/",
            &identity.delegation_id.to_string(),
            "/",
            &identity.transfer_id.to_string(),
        ]
        .concat();
        let ciphertext = vec![1, 2];
        let hash = serde_json::from_value(serde_json::json!(blake3::hash(&ciphertext).to_hex().to_string())).unwrap();
        let envelope = aves::machine::ContentEnvelope {
            signer: identity.recipient.clone(),
            recipient: identity.recipient.clone(),
            ciphertext_hash: hash,
            encapsulated_key: [0; 32],
            wrapped_key: vec![3],
            signature: [0; 64],
        };
        let content = EncryptedContent {
            execution_id,
            format_version: 1,
            ciphertext,
            envelopes: vec![envelope],
        };
        let file = PreparedPack {
            identity: identity.clone(),
            ciphertext_hash: *blake3::hash(&content.ciphertext).as_bytes(),
            content,
        };
        save_prepared(&path, &file).unwrap();
        let original = std::fs::read(&path).unwrap();
        let mut changed = identity;
        changed.wants.push("second".to_owned());
        assert!(matches!(
            read_prepared(&path, &changed),
            Err(TransferError::PreparedInvalid)
        ));
        save_prepared(&path, &file).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(read_prepared(&path, &file.identity).unwrap(), Some(file.content));
    }

    fn signature() -> gix::actor::SignatureRef<'static> {
        gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        }
    }

    #[test]
    fn transfer_store_can_generate_pack_without_project_worktree() {
        let directory = tempfile::tempdir().unwrap();
        let store = store_path(directory.path());
        std::fs::create_dir_all(&store).unwrap();
        let repo = gix::init_bare(&store).unwrap();
        let tree = repo
            .write_object(gix::objs::Tree::default())
            .unwrap()
            .detach();
        let id = repo
            .commit_as(
                signature(),
                signature(),
                "refs/heads/result",
                "result",
                tree,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        drop(repo);
        let request = PackRequest {
            wants: vec![id],
            haves: Vec::new(),
        };
        assert!(matches!(
            generate_from(&store, &request, &serve_dir(directory.path()), false),
            Err(TransferError::ServeLinkedLayout)
        ));
        let pack = generate_from(&store, &request, &serve_dir(directory.path()), true).unwrap();
        assert!(pack.path.is_file());
    }

    fn absent(byte: u8) -> ObjectId {
        ObjectId::from_hex(&[byte; 40]).unwrap()
    }

    /// Writes one commit whose root tree holds the given files as blobs.
    fn commit(repo: &gix::Repository, reference: &str, files: &[(&str, &[u8])], parents: Vec<ObjectId>) -> ObjectId {
        let entries = files
            .iter()
            .map(|(name, bytes)| gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryKind::Blob.into(),
                filename: (*name).into(),
                oid: repo.write_blob(*bytes).unwrap().detach(),
            })
            .collect();
        let tree = repo
            .write_object(&gix::objs::Tree { entries })
            .unwrap()
            .detach();
        repo.commit_as(signature(), signature(), reference, "fixture", tree, parents)
            .unwrap()
            .detach()
    }

    fn generate(
        root: &Path,
        serve: &Path,
        wants: Vec<ObjectId>,
        haves: Vec<ObjectId>,
    ) -> Result<GeneratedPack, TransferError> {
        generate_from(root, &PackRequest { wants, haves }, serve, false)
    }

    /// Reads the object count from the pack header: `PACK`, version (4 bytes), count (4 bytes, big-endian).
    fn header_count(path: &Path) -> u32 {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..4], b"PACK");
        u32::from_be_bytes(bytes[8..12].try_into().unwrap())
    }

    #[test]
    fn full_closure_pack_contains_commit_tree_and_blobs() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let first = commit(
            &repo,
            "refs/heads/fixture-full",
            &[("a", b"one"), ("b", b"two")],
            vec![],
        );
        drop(repo);

        let pack = generate(project.path(), serve.path(), vec![first], vec![]).unwrap();
        assert_eq!(header_count(&pack.path), 4);
    }

    #[test]
    fn have_boundary_excludes_ancestor_history_and_stays_complete() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let base = commit(
            &repo,
            "refs/heads/fixture-base",
            &[("a", b"one"), ("b", b"two")],
            vec![],
        );
        let child = commit(
            &repo,
            "refs/heads/fixture-child",
            &[("a", b"one"), ("b", b"two"), ("c", b"three")],
            vec![base],
        );
        drop(repo);

        // Full history would be 7 objects; with `base` as a have only the child commit, its tree and its blobs remain.
        let pack = generate(project.path(), serve.path(), vec![child], vec![base]).unwrap();
        assert_eq!(header_count(&pack.path), 5);
    }

    #[test]
    fn unknown_have_is_ignored_rather_than_bounding_the_walk() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let first = commit(
            &repo,
            "refs/heads/fixture-unknown",
            &[("a", b"one"), ("b", b"two")],
            vec![],
        );
        drop(repo);

        let pack = generate(project.path(), serve.path(), vec![first], vec![absent(b'9')]).unwrap();
        assert_eq!(header_count(&pack.path), 4);
    }

    #[test]
    fn descendant_have_does_not_hide_wanted_history() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let base = commit(&repo, "refs/heads/fixture-wanted", &[("a", b"one")], vec![]);
        let descendant = commit(&repo, "refs/heads/fixture-descendant", &[("a", b"one")], vec![base]);
        drop(repo);

        let pack = generate(project.path(), serve.path(), vec![base], vec![descendant]).unwrap();
        assert_eq!(header_count(&pack.path), 3);
    }

    #[test]
    fn empty_wants_is_a_typed_error() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        gix::init(project.path()).unwrap();
        assert!(matches!(
            generate(project.path(), serve.path(), vec![], vec![]),
            Err(TransferError::EmptyWants)
        ));
    }

    #[test]
    fn git_file_layout_is_refused() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".git"), "gitdir: elsewhere\n").unwrap();
        assert!(matches!(
            generate(project.path(), serve.path(), vec![absent(b'1')], vec![]),
            Err(TransferError::ServeLinkedLayout)
        ));
    }

    #[test]
    fn configured_filter_driver_is_refused() {
        let project = tempfile::tempdir().unwrap();
        let serve = tempfile::tempdir().unwrap();
        let repo = gix::init(project.path()).unwrap();
        let first = commit(&repo, "refs/heads/fixture-filter", &[("a", b"one")], vec![]);
        drop(repo);
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(project.path().join(".git").join("config"))
            .unwrap();
        std::io::Write::write_all(&mut config, b"[filter \"lfs\"]\n\tclean = cat\n").unwrap();
        drop(config);

        assert!(matches!(
            generate(project.path(), serve.path(), vec![first], vec![]),
            Err(TransferError::ServeFilterDriver)
        ));
    }
}
