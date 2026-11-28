use chrono::{Local, TimeZone as _};

pub(crate) const CLOSE_WITH_ESCAPE: &str = "Close · Esc";
pub(crate) const OPEN_MY_PROFILE: &str = "Open my profile";
pub(crate) const YOU: &str = "You";
pub(crate) const IDENTITY_UNAVAILABLE: &str = "Identity unavailable";
pub(crate) const IDENTITY_READ_FAILED: &str = "Your profile could not be loaded.";
pub(crate) const ROOT_READ_FAILED: &str =
    "Yach couldn’t read the root key status. Retry before making changes to your identity.";
pub(crate) const MACHINES_READ_FAILED: &str = "Machine inventory unavailable.";
pub(crate) const BILLS_READ_FAILED: &str = "Bills could not be loaded.";
pub(crate) const BILLS_LOADING: &str = "Loading Bills…";
pub(crate) const AVATAR_UNAVAILABLE: &str = "?";
pub(crate) const CHANGE_AVATAR: &str = "Change profile picture";
pub(crate) const AVATAR_SAVE_FAILED: &str =
    "The picture could not be saved. Choose a readable PNG or JPEG image and try again.";
pub(crate) const AVATAR_READ_FAILED: &str = "Your saved profile picture could not be loaded.";
pub(crate) const MACHINE_STATE_SEPARATOR: &str = " · ";
pub(crate) const PASSWORD_WRAPPING: &str = "Password";
const DEFAULT_PASSPHRASE_NAME: &str = "Passphrase";
const FIRST_APPROVAL_REASON: &str = "Approved your first ticket";
pub(crate) const SECURITY_KEY_WRAPPING: &str = "Security key";
pub(crate) const LOADING: &str = "Loading…";
pub(crate) const PROVIDER_UNAVAILABLE: &str = "Provider unavailable";
pub(crate) const ROOT_KEY_PREFIX: &str = "Root key · ";
pub(crate) const ROOTLESS: &str =
    "This machine has no root key. You can pair it with a machine that already holds your identity.";
pub(crate) const CERTIFIED: &str = "certified";
pub(crate) const NOT_CERTIFIED: &str = "This machine isn’t certified.";
pub(crate) const TRUST_BRANCH_UNAVAILABLE: &str = "Yach couldn’t check which machines are certified.";
pub(crate) const PAIR_MACHINE: &str = "Pair another machine";
pub(crate) const THIS_MACHINE: &str = "this machine";
pub(crate) const UNLOCKED_HERE: &str = "unlocked here";
pub(crate) const LOCKED_HERE: &str = "locked here";
pub(crate) const LIVENESS_UNAVAILABLE: &str = "Machine status unavailable";
pub(crate) const ROOT_STATE_UNREPORTED: &str = "Root key state not reported";
pub(crate) const KEYS: &str = "Keys";
pub(crate) const AUTHORITY: &str = "Authority";
pub(crate) const WRAPPING: &str = "Wrapping";
pub(crate) const ACTIONS: &str = "Actions";
pub(crate) const ROTATE: &str = "Rotate";
pub(crate) const REVOKE: &str = "Revoke";
pub(crate) const CERTIFIED_BY_YOU: &str = "certified by you";
pub(crate) const SONYA: &str = "Sonya";
pub(crate) const SONYA_KEY_UNAVAILABLE: &str = "Sonya key unavailable";
pub(crate) const ADD_KEY_WRAPPING: &str = "+ Add key wrapping";
pub(crate) const WRAPPING_ROTATION_UNAVAILABLE: &str = "Per-wrapping rotation is not available yet.";
pub(crate) const AGENT_KEY_ACTIONS_UNAVAILABLE: &str = "Agent key rotation and revocation are not available yet.";
pub(crate) const ADD_KEY_WRAPPING_HINT: &str = "Add a key wrapping in Settings.";
pub(crate) const CREDENTIALS: &str = "Credentials";
pub(crate) const UNAVAILABLE: &str = "Unavailable";
pub(crate) const CREDENTIALS_UNAVAILABLE_REASON: &str = "Yach doesn't hold or scan for tool logins.";
pub(crate) const NO_BILLS_EARNED: &str = "No Bills earned yet";
pub(crate) const ALL_BILLS_LINK: &str = "All Bills →";
pub(crate) const ROTATE_ROOT_KEY_LINK: &str = "Rotate my root key";
pub(crate) const ROTATION_LOCKED_UNAVAILABLE: &str = "Unlock your root key on this machine to rotate it.";
pub(crate) const ROTATION_NO_WRAPPINGS_UNAVAILABLE: &str =
    "Add a key wrapping in Settings before rotating your root key.";
pub(crate) const ROTATION_BUSY_UNAVAILABLE: &str = "Root-key rotation is already in progress.";

pub(crate) const ROTATION_TITLE: &str = "Rotate my root key";
pub(crate) const ROTATION_STEP_1: &str = "Make a new root key on this machine.";
pub(crate) const ROTATION_STEP_2: &str =
    "Record the rotation, signed by the old key, on the personal chain and on each project chain.";
pub(crate) const ROTATION_STEP_3: &str = "Re-seal this machine's key wrappings.";
pub(crate) const ROTATION_STEP_4: &str = "Re-issue the certificates for your other machines and for every agent key.";
pub(crate) const ROTATION_STEP_5: &str = "Re-wrap your encrypted records for the new key.";
pub(crate) const ROTATION_STEP_6: &str =
    "The other machines pick up the new key over the paired connection the next time each is online and unlocked.";
pub(crate) const ROTATION_UNLOCK_NOTE: &str =
    "Rotation runs only where your key is unlocked and makes the new root key on this machine.";
pub(crate) const ROTATION_RESTART_NOTE: &str = "Yach restarts when the rotation is done.";
pub(crate) const ROTATION_CONFIRM_NOTE: &str = "Nothing changes until you confirm.";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const ROTATE_ROOT_KEY: &str = "Rotate root key";

pub(crate) mod personal_validators {
    pub const TITLE: &str = "Personal chain validators";
    pub const PURPOSE: &str = "Choose which of your machines validate your personal chain.";
    pub const BOOTSTRAP_REQUIRED: &str = "Choose which of your certified machines creates your personal chain.";
    pub const CONFLICT: &str = "The personal-chain creator descriptor conflicts with the pinned descriptor.";
    pub const INITIALIZING: &str = "Your personal chain is initializing.";
    pub const SERVICES_UNAVAILABLE: &str = "Chain services are unavailable. No validator changes can be applied.";
    pub const ROOT_LOCKED: &str = "Unlock your root key to manage personal-chain validators.";
    pub const CREATOR_SELECTION_PENDING: &str = "Creator selection is required before the personal chain can start.";
    pub const CHAIN_UNAVAILABLE: &str = "Personal-chain state is unavailable.";
    pub const ROSTER_UNAVAILABLE: &str =
        "Yach couldn’t load your validator list. Retry before changing validator weights.";
    pub const NO_CERTIFIED_MACHINES: &str = "No certified machines are available.";
    pub const NO_VALIDATORS: &str = "No machines are assigned as validators.";
    pub(crate) const TOTAL: &str = "Total voting power";
    pub(crate) const PARTS: &str = "Split parts";
    pub(crate) const EFFECTIVE_WEIGHT: &str = "Effective weight";
    pub const POWER_RECORD: &str = "Voting power";
    pub const SPLIT_RECORD: &str = "Machine split";
    pub const ADMITTED: &str = "Admitted";
    pub const COMMITTED: &str = "Committed";
    pub const REJECTED: &str = "Rejected; the previous roster remains in force.";
    pub const ABSENT: &str = "Not submitted";
    pub const APPLY: &str = "Apply validator changes";
    pub const ADD: &str = "Add validator";
    pub const REMOVE: &str = "Remove validator";
    pub const SELECT_CREATOR: &str = "Select as creator";
    pub const UPDATE_FAILED: &str = "Validator changes could not be applied.";
    pub const CREATOR_FAILED: &str = "Creator selection could not be saved.";
    pub const CREATOR_AUTHORITY_UNAVAILABLE: &str =
        "Creator selection is unavailable until root authority is reported.";
    pub const DECREASE: &str = "−";
    pub const INCREASE: &str = "+";
    pub const DECREASE_TOTAL: &str = "Decrease total voting power";
    pub const INCREASE_TOTAL: &str = "Increase total voting power";
    pub const DECREASE_PARTS: &str = "Decrease split parts";
    pub const INCREASE_PARTS: &str = "Increase split parts";

    fn value(value: u64) -> String {
        value.to_string()
    }

    pub fn machine(key: &str) -> String {
        let mut label = String::from("Machine · ");
        label.push_str(key);
        label
    }

    pub fn effective_weight(weight: u64) -> String {
        let mut label = String::from(EFFECTIVE_WEIGHT);
        label.push_str(": ");
        label.push_str(&value(weight));
        label
    }

    pub fn parts(parts: u64) -> String {
        let mut label = String::from(PARTS);
        label.push_str(": ");
        label.push_str(&value(parts));
        label
    }

    pub fn total(total: u64) -> String {
        let mut label = String::from(TOTAL);
        label.push_str(": ");
        label.push_str(&value(total));
        label
    }

    pub fn submission_status(record: &str, status: &str) -> String {
        let mut label = String::from(record);
        label.push_str(": ");
        label.push_str(status);
        label
    }
}

pub(crate) mod sharing_notices {
    pub const NEW_STORY: &str = "New story shared with you";
    pub const OPEN_STORY: &str = "Open";
    pub const STORIES_UNAVAILABLE: &str = "Shared story notices could not be loaded.";
    pub fn story_project(project: &str) -> String {
        format!("Project: {project}")
    }
    pub const TITLE: &str = "Sharing invitations";
    pub const PURPOSE: &str = "Review invitations to shared projects and open stories shared with you.";
    pub const LOADING: &str = "Loading sharing invitations…";
    pub const RECEIPTS_LOADING: &str = "Checking local receipt state…";
    pub const RECEIPTS_UNAVAILABLE: &str = "Local receipt state is unavailable.";
    pub const UNAVAILABLE: &str = "Yach couldn’t load sharing invitations. You can still open your projects.";
    pub const EMPTY: &str = "No sharing invitations or decisions have been received.";
    pub const RETRY: &str = "Retry";
    pub const INVITATION_PENDING: &str = "Invitation received";
    pub const ACCEPTANCE_RECEIVED: &str = "Your acceptance is on the personal chain.";
    pub const DISMISSAL_RECEIVED: &str = "Your dismissal is on the personal chain.";
    pub const APPROVED: &str = "The owner approved your membership.";
    pub const DENIED: &str = "The owner denied your membership.";
    pub const ADMITTED: &str = "Locally admitted; waiting for personal-chain commitment.";
    pub const PREPARED: &str = "Prepared locally; not yet admitted to consensus.";
    pub const COMMITTED: &str = "Committed on your personal chain.";
    pub const REJECTED: &str = "Rejected by personal-chain consensus.";
    pub const SIGNER_UNAVAILABLE: &str = "Signing machine unavailable.";
    pub const RESPONSE_PENDING: &str = "No response has been recorded yet.";
    pub const CONSENSUS_PENDING: &str = "Consensus cannot advance yet; this response is not committed.";
    pub const ACCEPT: &str = "Accept";
    pub const DISMISS: &str = "Dismiss";
    pub const STALE: &str = "This invitation changed. Reload the notice before responding.";
    pub const CONFLICT: &str = "A conflicting response is already recorded for this invitation.";
    pub const ACTION_FAILED: &str = "Your response could not be sent to the originally connected machine.";

    pub fn invitation(id: &str) -> String {
        let mut label = String::from("Invitation · ");
        label.push_str(id);
        label
    }

    pub fn revision(revision: u64) -> String {
        let mut label = String::from("Revision ");
        label.push_str(&revision.to_string());
        label
    }

    pub fn signed_by(machine: &str) -> String {
        let mut label = String::from("Signed by machine · ");
        label.push_str(machine);
        label
    }
}

pub(crate) const ALL_BILLS_TITLE: &str = "All Bills";
pub(crate) const BACK_TO_MYSELF: &str = "← Myself";
pub(crate) const ALL_BILLS_READ_FAILED: &str = "Bills could not be loaded.";
pub(crate) const ALL_BILLS_LOADING: &str = "Loading Bills…";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const SONYA_AVATAR: &str = "S";

/// Number of earned Bills, out of the fixed ten-slot album.
pub(crate) fn bill_count(earned: usize) -> String {
    format!("{earned} of 10 Bills")
}

/// Formats the public root fingerprint label.
pub(crate) fn root_fingerprint(fingerprint: &str) -> String {
    let mut label = String::from(ROOT_KEY_PREFIX);
    label.push_str(fingerprint);
    label
}

/// Labels the selected harness without inventing one when it is unavailable.
pub(crate) fn harness(provider: &str) -> String {
    format!("Harness: {provider}")
}

/// Formats one unlock mechanism's displayed name and kind.
pub(crate) fn mechanism_name(name: &str, password: bool) -> String {
    let mut label = String::from(if password && name == "Passphrase" {
        DEFAULT_PASSPHRASE_NAME
    } else {
        name
    });
    label.push_str(MACHINE_STATE_SEPARATOR);
    label.push_str(if password {
        PASSWORD_WRAPPING
    } else {
        SECURITY_KEY_WRAPPING
    });
    label
}

/// Words the built-in first approval reason while preserving user-supplied reasons.
pub(crate) fn bill_reason(reason: &str) -> &str {
    match reason {
        "Approved your first ticket" => FIRST_APPROVAL_REASON,
        other => other,
    }
}

/// Compact count shown in the All Bills header.
pub(crate) fn album_count(earned: usize) -> String {
    format!("{earned} of 10")
}

/// Album positions are numbered without invented names or scenes.
pub(crate) const ALBUM_LABELS: [&str; 10] = ["01", "02", "02", "02", "03", "03", "03", "03", "03", "04"];

pub(crate) fn album_stamp_accessible(number: &str, position: usize, earned: bool, selected: bool) -> String {
    let state = if selected { "selected" } else { "not selected" };
    if earned {
        format!("Earned Bill {number}, album position {position}, {state}")
    } else {
        format!("Unearned Bill {number}, album position {position}, {state}")
    }
}

/// Local date on which a Bill was earned.
pub(crate) fn earned_date(earned_at_secs: i64) -> String {
    Local
        .timestamp_opt(earned_at_secs, 0)
        .single()
        .map(|at| at.format("%b %-d, %Y").to_string())
        .unwrap_or_default()
}
pub(crate) fn full_hex(key: &[u8; 32]) -> String {
    use std::fmt::Write as _;

    let mut result = String::with_capacity(64);
    for byte in key {
        let _ = write!(result, "{byte:02x}");
    }
    result
}
