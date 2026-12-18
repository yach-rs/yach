pub(crate) mod builds;
pub(crate) mod documents;
pub(crate) mod pairing;
pub(crate) mod project;
pub(crate) mod reviews;
pub(crate) mod ticket;
pub(crate) mod ticket_archive;
pub(crate) mod ticket_archive_artifact;
pub(crate) mod ticket_archive_purge;
pub(crate) mod ticket_archive_share;
pub(crate) mod user;

pub(crate) const TASK_CAPTURE_FIELD_INVALID: &str = "The capture field must be an existing file list.";
pub(crate) const GATE_QUORUM_VOTE_REFUSED: &str = "Quorum gates do not accept votes.";
