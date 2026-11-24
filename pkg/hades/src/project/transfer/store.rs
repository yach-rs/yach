use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::config::tree::Committer;
use gix::refs::transaction::PreviousValue;
use uuid::Uuid;

use super::{TransferError, git_error, io_at};

const REF_PREFIX: &str = "refs/heads/";
const REF_ROOT: &str = "yach/";
const COMMITTER_NAME: &str = "Yach";
const COMMITTER_EMAIL: &str = "yach@localhost";

/// The outcome of publishing a create-only transfer ref.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefPublication {
    /// The ref did not exist and now points at the target.
    Created,
    /// The ref already pointed at the same target.
    Unchanged,
}

/// Returns the Yach-owned bare Git store path under the configuration directory.
pub(crate) fn store_path(config_dir: &Path) -> PathBuf {
    config_dir.join("transfer").join("git")
}

fn result_ref(id: Uuid) -> String {
    ["yach/delegation-results/", &id.to_string()].concat()
}

/// Keep the receiver's result commit reachable independently of the execution workspace.
pub(crate) fn pin_delegation_result(config_dir: &Path, id: Uuid, commit: &str) -> Result<(), TransferError> {
    let target = ObjectId::from_hex(commit.as_bytes()).map_err(git_error)?;
    let mut repo = open_or_init(&store_path(config_dir))?;
    publish_ref_create_only(&mut repo, &result_ref(id), target)?;
    Ok(())
}

/// Remove only the result ref still pointing at the frozen result commit.
pub(crate) fn unpin_delegation_result(config_dir: &Path, id: Uuid, commit: &str) -> Result<(), TransferError> {
    let target = ObjectId::from_hex(commit.as_bytes()).map_err(git_error)?;
    let path = store_path(config_dir);
    let mut repo = gix::open(&path).map_err(git_error)?;
    {
        let mut config = repo.config_snapshot_mut();
        config
            .set_value(&Committer::NAME, COMMITTER_NAME)
            .map_err(git_error)?;
        config
            .set_value(&Committer::EMAIL, COMMITTER_EMAIL)
            .map_err(git_error)?;
        config.commit().map_err(git_error)?;
    }
    let name = [REF_PREFIX, &result_ref(id)].concat();
    if let Some(reference) = repo.try_find_reference(name.as_str()).map_err(git_error)? {
        if reference.try_id().map(|id| id.detach()) != Some(target) {
            return Err(TransferError::RefOccupied(name));
        }
        reference.delete().map_err(git_error)?;
    }
    Ok(())
}

/// Opens the bare store, creating it when absent. Never touches a user working directory.
pub(super) fn open_or_init(path: &Path) -> Result<gix::Repository, TransferError> {
    if path.join("HEAD").is_file() {
        gix::open(path).map_err(git_error)
    } else {
        std::fs::create_dir_all(path).map_err(io_at(path))?;
        gix::init_bare(path).map_err(git_error)
    }
}

/// Accepts only the hash kind supported by jj's external Git backend.
pub(super) fn ensure_supported_hash(repo: &gix::Repository) -> Result<gix::hash::Kind, TransferError> {
    validate_hash_kind(repo.object_hash())
}

fn validate_hash_kind(kind: gix::hash::Kind) -> Result<gix::hash::Kind, TransferError> {
    match kind {
        gix::hash::Kind::Sha1 => Ok(kind),
        other => Err(TransferError::UnsupportedHashKind(other)),
    }
}

/// Validates a transfer ref name: `yach/` prefix, no empty, dot-edged or `.lock` segments, and
/// only ASCII alphanumerics, `-`, `_` and `.` within segments. Mirrors the commit-back contract.
pub(super) fn validate_ref_name(name: &str) -> Result<(), TransferError> {
    let valid = name.starts_with(REF_ROOT)
        && !name.ends_with('/')
        && !name.contains("//")
        && !name.contains("..")
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        });
    if valid {
        Ok(())
    } else {
        Err(TransferError::RefInvalid(name.to_owned()))
    }
}

/// Creates `refs/heads/<name>` only if absent. Equal targets are idempotent; other targets are rejected.
pub(super) fn publish_ref_create_only(
    repo: &mut gix::Repository,
    name: &str,
    target: ObjectId,
) -> Result<RefPublication, TransferError> {
    validate_ref_name(name)?;
    repo.find_commit(target).map_err(git_error)?;
    {
        let mut config = repo.config_snapshot_mut();
        config
            .set_value(&Committer::NAME, COMMITTER_NAME)
            .map_err(git_error)?;
        config
            .set_value(&Committer::EMAIL, COMMITTER_EMAIL)
            .map_err(git_error)?;
        config.commit().map_err(git_error)?;
    }
    let full = [REF_PREFIX, name].concat();
    if let Some(reference) = repo.try_find_reference(full.as_str()).map_err(git_error)? {
        return if reference.try_id().is_some_and(|id| id.detach() == target) {
            Ok(RefPublication::Unchanged)
        } else {
            Err(TransferError::RefOccupied(name.to_owned()))
        };
    }
    match repo.reference(
        full.as_str(),
        target,
        PreviousValue::MustNotExist,
        "yach transfer ingest",
    ) {
        Ok(_) => Ok(RefPublication::Created),
        Err(error) => match repo.try_find_reference(full.as_str()).map_err(git_error)? {
            Some(reference) if reference.try_id().is_some_and(|id| id.detach() == target) => {
                Ok(RefPublication::Unchanged)
            }
            Some(_) => Err(TransferError::RefOccupied(name.to_owned())),
            None => Err(git_error(error)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_rejects_sha256_for_jj_backend() {
        assert_eq!(
            validate_hash_kind(gix::hash::Kind::Sha1).unwrap(),
            gix::hash::Kind::Sha1
        );
        assert!(matches!(
            validate_hash_kind(gix::hash::Kind::Sha256),
            Err(TransferError::UnsupportedHashKind(gix::hash::Kind::Sha256))
        ));
    }

    #[test]
    fn ref_names_follow_the_yach_contract() {
        assert!(validate_ref_name("yach/ticket-1/stage_2.final").is_ok());
        for name in [
            "main",
            "yach/",
            "yach//x",
            "yach/a..b",
            "yach/a.lock",
            "yach/.hidden",
            "yach/a b",
        ] {
            assert!(validate_ref_name(name).is_err(), "{name} should be rejected");
        }
    }

    #[test]
    fn create_only_ref_is_idempotent_and_rejects_other_targets() {
        let dir = tempfile::tempdir().unwrap();
        let mut repo = open_or_init(&dir.path().join("git")).unwrap();
        let tree = ObjectId::empty_tree(repo.object_hash());
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        let first = repo
            .commit_as(
                signature,
                signature,
                "refs/heads/root-fixture",
                "one",
                tree,
                std::iter::empty::<ObjectId>(),
            )
            .unwrap()
            .detach();
        let second = repo
            .commit_as(
                signature,
                signature,
                "refs/heads/child-fixture",
                "two",
                tree,
                std::iter::once(first),
            )
            .unwrap()
            .detach();
        assert_eq!(
            publish_ref_create_only(&mut repo, "yach/t/s", first).unwrap(),
            RefPublication::Created
        );
        assert_eq!(
            publish_ref_create_only(&mut repo, "yach/t/s", first).unwrap(),
            RefPublication::Unchanged
        );
        assert!(matches!(
            publish_ref_create_only(&mut repo, "yach/t/s", second),
            Err(TransferError::RefOccupied(_))
        ));
    }
}
