use chrono::{Local, TimeZone as _};

pub(crate) const TITLE: &str = "Myself";
pub(crate) const OPEN_MY_PROFILE: &str = "Open my profile";
pub(crate) const COMMANDS: &str = "Commands ⌘K";
pub(crate) const YOU: &str = "You";
pub(crate) const IDENTITY_UNAVAILABLE: &str = "Identity unavailable";
pub(crate) const IDENTITY_READ_FAILED: &str = "Your profile could not be loaded.";
pub(crate) const ROOT_READ_FAILED: &str = "Root state unavailable.";
pub(crate) const MACHINES_READ_FAILED: &str = "Machine inventory unavailable.";
pub(crate) const BILLS_READ_FAILED: &str = "Bills could not be loaded.";
pub(crate) const BILLS_LOADING: &str = "Loading Bills…";
pub(crate) const AVATAR_UNAVAILABLE: &str = "?";
pub(crate) const CHANGE_AVATAR: &str = "Change profile picture";
pub(crate) const AVATAR_SAVE_FAILED: &str =
    "The picture could not be saved. Choose a readable PNG or JPEG image and try again.";
pub(crate) const AVATAR_READ_FAILED: &str = "Your saved profile picture could not be loaded.";
pub(crate) const AVATAR_STORAGE_FAILED: &str = "The profile picture could not be stored or read.";
pub(crate) const MACHINE_STATE_SEPARATOR: &str = " · ";
pub(crate) const PASSWORD_WRAPPING: &str = "Password";
pub(crate) const SECURITY_KEY_WRAPPING: &str = "Security key";
pub(crate) const LOADING: &str = "Loading…";
pub(crate) const PROVIDER_UNAVAILABLE: &str = "Provider unavailable";
pub(crate) const ROOT_KEY_PREFIX: &str = "Root key · ";
pub(crate) const ROOTLESS: &str = "No root key is present on this machine.";
pub(crate) const CERTIFIED: &str = "certified";
pub(crate) const TRUST_BRANCH_UNAVAILABLE: &str = "Trust status unavailable.";
pub(crate) const PAIR_MACHINE: &str = "Pair another machine";
pub(crate) const THIS_MACHINE: &str = "this machine";
pub(crate) const UNLOCKED_HERE: &str = "unlocked here";
pub(crate) const LOCKED_HERE: &str = "locked here";
// Shared with machine-management surfaces; retain those established remote-state labels.
pub(crate) use super::machines::{LIVENESS_UNAVAILABLE, ROOT_STATE_UNREPORTED};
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
    pub(crate) const TITLE: &str = "Personal chain validators";
    pub(crate) const BOOTSTRAP_REQUIRED: &str = "Choose which of your certified machines creates your personal chain.";
    pub(crate) const CONFLICT: &str = "The personal-chain creator descriptor conflicts with the pinned descriptor.";
    pub(crate) const INITIALIZING: &str = "Your personal chain is initializing.";
    pub(crate) const SERVICES_UNAVAILABLE: &str =
        "Chain services are unavailable. No validator changes can be applied.";
    pub(crate) const ROOT_LOCKED: &str = "Unlock your root key to manage personal-chain validators.";
    pub(crate) const CREATOR_SELECTION_PENDING: &str =
        "Creator selection is required before the personal chain can start.";
    pub(crate) const CHAIN_UNAVAILABLE: &str = "Personal-chain state is unavailable.";
    pub(crate) const ROSTER_UNAVAILABLE: &str = "Validator roster is unavailable.";
    pub(crate) const NO_CERTIFIED_MACHINES: &str = "No certified machines are available.";
    pub(crate) const NO_VALIDATORS: &str = "No machines are assigned as validators.";
    pub(crate) const TOTAL: &str = "Total voting power";
    pub(crate) const PARTS: &str = "Split parts";
    pub(crate) const EFFECTIVE_WEIGHT: &str = "Effective weight";
    pub(crate) const POWER_RECORD: &str = "Voting power";
    pub(crate) const SPLIT_RECORD: &str = "Machine split";
    pub(crate) const ADMITTED: &str = "Admitted";
    pub(crate) const COMMITTED: &str = "Committed";
    pub(crate) const REJECTED: &str = "Rejected; the previous roster remains in force.";
    pub(crate) const ABSENT: &str = "Not submitted";
    pub(crate) const APPLY: &str = "Apply validator changes";
    pub(crate) const ADD: &str = "Add validator";
    pub(crate) const REMOVE: &str = "Remove validator";
    pub(crate) const SELECT_CREATOR: &str = "Select as creator";
    pub(crate) const UPDATE_FAILED: &str = "Validator changes could not be applied.";
    pub(crate) const CREATOR_FAILED: &str = "Creator selection could not be saved.";
    pub(crate) const CREATOR_AUTHORITY_UNAVAILABLE: &str =
        "Creator selection is unavailable until root authority is reported.";
    pub(crate) const DECREASE: &str = "−";
    pub(crate) const INCREASE: &str = "+";
    pub(crate) const DECREASE_TOTAL: &str = "Decrease total voting power";
    pub(crate) const INCREASE_TOTAL: &str = "Increase total voting power";
    pub(crate) const DECREASE_PARTS: &str = "Decrease split parts";
    pub(crate) const INCREASE_PARTS: &str = "Increase split parts";

    fn value(value: u64) -> String {
        value.to_string()
    }

    pub(crate) fn machine(key: &str) -> String {
        let mut label = String::from("Machine · ");
        label.push_str(key);
        label
    }

    pub(crate) fn effective_weight(weight: u64) -> String {
        let mut label = String::from(EFFECTIVE_WEIGHT);
        label.push_str(": ");
        label.push_str(&value(weight));
        label
    }

    pub(crate) fn parts(parts: u64) -> String {
        let mut label = String::from(PARTS);
        label.push_str(": ");
        label.push_str(&value(parts));
        label
    }

    pub(crate) fn total(total: u64) -> String {
        let mut label = String::from(TOTAL);
        label.push_str(": ");
        label.push_str(&value(total));
        label
    }

    pub(crate) fn submission_status(record: &str, status: &str) -> String {
        let mut label = String::from(record);
        label.push_str(": ");
        label.push_str(status);
        label
    }
}

pub(crate) mod sharing_notices {
    pub(crate) const NEW_STORY: &str = "New story shared with you";
    pub(crate) const OPEN_STORY: &str = "Open";
    pub(crate) const STORIES_UNAVAILABLE: &str = "Shared story notices could not be loaded.";
    pub(crate) fn story_project(project: &str) -> String {
        format!("Project: {project}")
    }
    pub(crate) const TITLE: &str = "Sharing invitations";
    pub(crate) const LOADING: &str = "Loading sharing notices…";
    pub(crate) const RECEIPTS_LOADING: &str = "Checking local receipt state…";
    pub(crate) const RECEIPTS_UNAVAILABLE: &str = "Local receipt state is unavailable.";
    pub(crate) const UNAVAILABLE: &str = "Sharing notices are unavailable.";
    pub(crate) const EMPTY: &str = "No sharing invitations or decisions have been received.";
    pub(crate) const RETRY: &str = "Retry";
    pub(crate) const INVITATION_PENDING: &str = "Invitation received";
    pub(crate) const ACCEPTANCE_RECEIVED: &str = "Your acceptance is on the personal chain.";
    pub(crate) const DISMISSAL_RECEIVED: &str = "Your dismissal is on the personal chain.";
    pub(crate) const APPROVED: &str = "The owner approved your membership.";
    pub(crate) const DENIED: &str = "The owner denied your membership.";
    pub(crate) const ADMITTED: &str = "Locally admitted; waiting for personal-chain commitment.";
    pub(crate) const PREPARED: &str = "Prepared locally; not yet admitted to consensus.";
    pub(crate) const COMMITTED: &str = "Committed on your personal chain.";
    pub(crate) const REJECTED: &str = "Rejected by personal-chain consensus.";
    pub(crate) const SIGNER_UNAVAILABLE: &str = "Signing machine unavailable.";
    pub(crate) const RESPONSE_PENDING: &str = "No response has been recorded yet.";
    pub(crate) const CONSENSUS_PENDING: &str = "Consensus cannot advance yet; this response is not committed.";
    pub(crate) const ACCEPT: &str = "Accept";
    pub(crate) const DISMISS: &str = "Dismiss";
    pub(crate) const STALE: &str = "This invitation changed. Reload the notice before responding.";
    pub(crate) const CONFLICT: &str = "A conflicting response is already recorded for this invitation.";
    pub(crate) const ACTION_FAILED: &str = "Your response could not be sent to the originally connected machine.";

    pub(crate) fn invitation(id: &str) -> String {
        let mut label = String::from("Invitation · ");
        label.push_str(id);
        label
    }

    pub(crate) fn revision(revision: u64) -> String {
        let mut label = String::from("Revision ");
        label.push_str(&revision.to_string());
        label
    }

    pub(crate) fn signed_by(machine: &str) -> String {
        let mut label = String::from("Signed by machine · ");
        label.push_str(machine);
        label
    }
}

pub(crate) const ALL_BILLS_TITLE: &str = "All Bills";
pub(crate) const ALL_BILLS_CLOSE: &str = "Close All Bills";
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
    let mut label = String::from(name);
    label.push_str(MACHINE_STATE_SEPARATOR);
    label.push_str(if password {
        PASSWORD_WRAPPING
    } else {
        SECURITY_KEY_WRAPPING
    });
    label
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
