pub(crate) const TITLE: &str = "Machines";
pub(crate) const THIS_MACHINE: &str = "This machine";
pub(crate) const LOADING: &str = "Loading machines…";
pub(crate) const LOAD_FAILED: &str = "Machines could not be loaded.";
pub(crate) const OPERATION_INTERRUPTED: &str = "The operation was interrupted. Try again.";
pub(crate) const NAME: &str = "Name";
pub(crate) const RENAME: &str = "Rename";
pub(crate) const RENAMING: &str = "Saving…";
pub(crate) const RENAME_EMPTY: &str = "Enter a machine name.";
pub(crate) const RENAMED: &str = "Machine renamed.";
pub(crate) const ADMITTED_PEERS: &str = "Admitted machines";
pub(crate) const NO_PEERS: &str = "No other machines are admitted.";
pub(crate) const PLAINTEXT_ROOT_GUIDANCE: &str =
    "A plaintext root is not protected by an app password. Add one to protect this identity.";
pub(crate) const PAIR: &str = "Pair another machine";
pub(crate) const PAIR_MOBILE: &str = "Pair mobile";
pub(crate) const MOBILE_CONNECTED: &str = "Connected with your machine";
pub(crate) const QR_FAILED: &str = "The invitation could not be encoded as a QR code.";
pub(crate) const INVITATION_EXPIRED: &str = "The invitation expired. Create a new one to pair.";
pub(crate) const INVITE_ROOT_REQUIRED: &str =
    "To invite a machine, unlock a root protected by at least one security mechanism.";
pub(crate) const ACCEPT_ROOT_REQUIRED: &str =
    "Unlock the encrypted root, or use a rootless machine, before pairing. An unencrypted root cannot pair.";
pub(crate) const INVALID_INVITATION: &str = "This invitation is invalid.";
pub(crate) const INVITATION: &str = "Invitation";
pub(crate) const ACCEPT_WARNING: &str = "Identity adoption will replace this profile's local history. After confirmation, Yach will exit and must be restarted.";
pub(crate) const ADOPTION_RESTART_REQUIRED: &str =
    "Identity adoption is staged. Restart Yach to continue; local history will be replaced.";
pub(crate) const INVITATION_SECRET_WARNING: &str =
    "Share this short-lived invitation only with the machine you intend to pair. It expires after 15 minutes.";
pub(crate) const CHECK_CANDIDATES: &str = "Check for connecting machine";
pub(crate) const AUTHENTICATED_PEER: &str = "Authenticated machine — verify this identity before confirming trust:";
pub(crate) const CONFIRM_TRUST: &str = "Confirm trust";
pub(crate) const PAIRING_BUSY: &str = "Connecting…";
pub(crate) const TRANSPORT_PAIRED: &str =
    "Transport trust established locally. The joining machine can now request identity certification.";
pub(crate) const ACCEPT: &str = "Accept invitation";
pub(crate) const REMOVE: &str = "Remove machine";
pub(crate) const REMOVING: &str = "Removing — delivery pending";
pub(crate) const REMOVED: &str = "Removed";
pub(crate) const PENDING_PEERS: &str = "Awaiting delivery to:";
pub(crate) const REMOVAL_WARNING: &str = "A removed machine keeps anything it could already read.";
pub(crate) const REMOVAL_STARTED: &str = "Machine removal recorded. Delivery will retry until complete.";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const REFRESH: &str = "Check again";
pub(crate) const PLACE_TITLE: &str = "Move phase to";
pub(crate) const PLACE_FAILED: &str = "The phase couldn't be moved. Try again.";
pub(crate) const PLACE_SAVED: &str = "Placement saved. Close this dialog to continue.";
pub(crate) const ROUTINE_MOVE_TITLE: &str = "Move routine to another machine";
pub(crate) const ROUTINE_MOVE_SELECT: &str = "Choose a routine";
pub(crate) const ROUTINE_MOVE_MACHINE: &str = "Choose an admitted machine";
pub(crate) const ROUTINE_MOVE_EMPTY: &str = "No routines are available.";
pub(crate) const ROUTINE_MOVE_LOAD_FAILED: &str = "Routines or machines could not be loaded.";
pub(crate) const ROUTINE_MOVE_SAVED: &str = "Routine moved. Close this dialog to continue.";

pub(crate) fn peer_label(key: &str) -> String {
    format!("Machine {}", &key[..key.len().min(8)])
}

pub(crate) fn rename_failed(error: &str) -> String {
    format!("The machine could not be renamed: {error}")
}

pub(crate) fn admitted_count(count: usize) -> String {
    format!("{ADMITTED_PEERS} ({count})")
}
pub(crate) const SAME_USER_PAIRING_INTENT: &str = "Pair another machine belonging to you.";
