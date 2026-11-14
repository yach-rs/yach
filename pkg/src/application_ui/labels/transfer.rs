use std::fmt::{Debug, Display};
use std::path::Path;

pub(crate) fn io_failed(path: &Path) -> String {
    format!("The transfer store could not access {}", path.display())
}
pub(crate) const GIT_FAILED: &str = "A Git store operation failed";
pub(crate) const WORKER_FAILED: &str = "The transfer worker did not complete";
pub(crate) fn object_missing(id: &impl Display) -> String {
    format!("Object {id} is missing from the received closure")
}
pub(crate) fn object_kind(id: &impl Display) -> String {
    format!("Object {id} is present but has the wrong kind for its tree reference")
}
pub(crate) fn target_not_wanted(id: &impl Display) -> String {
    format!("Target {id} is not among the wanted commits")
}
pub(crate) fn unsupported_hash_kind(kind: &impl Debug) -> String {
    format!("The object hash kind {kind:?} is not supported by transfer")
}
pub(crate) fn ref_invalid(name: &str) -> String {
    format!("Ref name {name} is not a valid transfer ref")
}
pub(crate) fn ref_occupied(name: &str) -> String {
    format!("Ref {name} already points at a different target")
}
pub(crate) const REMOTE_UNAVAILABLE: &str = "Remote repository fetch is unavailable until the transport is planned";
pub(crate) const EMPTY_WANTS: &str = "A pack request needs at least one wanted commit";
pub(crate) const SERVE_LINKED_LAYOUT: &str =
    "This repository layout is not served: linked worktrees, alternates and git-file layouts are refused";
pub(crate) const SERVE_FILTER_DRIVER: &str = "Repositories with configured filter drivers are not served";
pub(crate) const SERVE_PACK_TOO_LARGE: &str = "The generated pack has more objects than the pack header can carry";
pub(crate) const SERVE_NO_TRAILER: &str = "The pack writer finished without a trailer digest";
pub(crate) const FETCH_DESCRIPTOR_INVALID: &str =
    "The repository transfer descriptor is invalid or does not match the request";
pub(crate) const FETCH_MACHINE_FAILED: &str = "The machine could not fetch or decrypt the repository transfer";
pub(crate) const FETCH_CLEANUP_FAILED: &str = "The repository transfer pin could not be released";
pub(crate) const FETCH_TOO_LARGE: &str = "The repository transfer exceeds the receiver size limit";
pub(crate) const FETCH_SCRATCH_PARENT_MISSING: &str = "scratch path has a parent";
