//! Identity & machines settings text: root custody, unlock mechanisms and certified keys.

pub(crate) const AREA_TITLE: &str = "Identity & machines";
pub(crate) const ENCLAVE_SERVICE_REQUIRED: &str = "The enclave management service is not registered.";
pub(crate) const ADOPTION_BUNDLE_MISMATCH: &str =
    "The pending identity adoption does not match its verified pairing bundle.";
pub(crate) const LOADING: &str = "Loading identity…";
pub(crate) const UNAVAILABLE: &str = "Identity status is unavailable on this machine. Nothing shown here is current.";
pub(crate) const LOAD_FAILED: &str = "Retry to read the current identity state.";
pub(crate) const OPERATION_INTERRUPTED: &str =
    "The identity operation did not finish. Retry to read the current state.";
pub(crate) const KEY_TITLE: &str = "Identity key";
pub(crate) const ROOTLESS_BODY: &str = "This machine holds no identity root.";
pub(crate) const PUBLIC_IDENTITY: &str = "Public identity";
pub(crate) const PUBLIC_IDENTITY_UNAVAILABLE: &str = "Public identity is unavailable. Retry to read current facts.";
pub(crate) const PUBLIC_NAME_MISSING: &str = "No public name has been set.";
pub(crate) const CERTIFIED_KEYS_UNAVAILABLE: &str = "Certified key details are not available yet.";
pub(crate) const CERTIFIED_KEYS: &str = "Certified machine keys";
pub(crate) const NO_CERTIFIED_KEYS: &str = "No certified machine keys are recorded.";
pub(crate) const SONYA_KEY: &str = "This machine's Sonya key";
pub(crate) const SONYA_KEY_UNAVAILABLE: &str = "This machine's Sonya key is unavailable.";
pub(crate) const ROOTLESS_ACTIONS: &str = "Root-controlled actions need a machine that holds the identity root.";
pub(crate) const STATE_PLAINTEXT: &str = "Stored unencrypted in this machine's keyring.";
pub(crate) const STATE_LOCKED: &str = "Locked. Unlock with a security mechanism to use root actions.";
pub(crate) const STATE_UNLOCKED: &str = "Unlocked for this session.";
pub(crate) const ROTATE: &str = "Rotate keys";
pub(crate) const REMOVAL_ROTATION_SUGGESTION: &str = "A machine was removed. Consider rotating your keys.";
pub(crate) const REMOVAL_ROTATION_UNAVAILABLE: &str = "Rotation needs an unlocked local root and an unlock mechanism.";
pub(crate) const ROTATE_LOCKED: &str = "Unlock the root to rotate it. Add an unlock mechanism if none exists.";
pub(crate) const ROTATE_EXPLANATION: &str = "Choose whether to update or remove each unlock mechanism. Keep at least one. Enter a new passphrase or touch the security key when prompted. After rotation, Yach must exit and be restarted.";
pub(crate) const ROTATE_UPDATE: &str = "Update";
pub(crate) const ROTATE_REMOVE: &str = "Remove during rotation";
pub(crate) const ROTATE_CANCEL: &str = "Cancel";
pub(crate) const ROTATE_CONFIRM: &str = "Rotate root";
pub(crate) const ROTATE_RESTART_REQUIRED: &str = "Rotation completed locally. Yach must exit; restart it to continue.";
pub(crate) const ROTATE_EXIT: &str = "Exit Yach";
pub(crate) const ROTATION_DELIVERY_LOADING: &str = "Loading rotation delivery status…";
pub(crate) const ROTATION_DELIVERY_FAILED: &str = "Rotation delivery status is unavailable. Retry to read it.";
pub(crate) const ROTATION_DELIVERY_NONE: &str = "No rotation deliveries are currently pending.";
pub(crate) const ROTATION_DELIVERY_PENDING: &str = "Rotation delivery awaiting these machines:";
pub(crate) const AUTHORITY_TITLE: &str = "Sonya decision authority";
pub(crate) const AUTHORITY_EXPLANATION: &str = "This is local policy. A denial at any applicable project, ticket or flow overrides the general grant. Verified Sonya session identity is not available yet; this policy does not establish that Sonya can act.";
pub(crate) const AUTHORITY_LOADING: &str = "Loading local authority…";
pub(crate) const AUTHORITY_FAILED: &str =
    "Local authority or available work could not be read or confirmed. Retry to see current values.";
pub(crate) const AUTHORITY_ROOTLESS: &str = "This machine has no local root. Authority is read-only here.";
pub(crate) const AUTHORITY_LOCKED: &str = "Unlock the local root to change authority.";
pub(crate) const AUTHORITY_GRANTED: &str = "General permission is granted.";
pub(crate) const AUTHORITY_NOT_GRANTED: &str = "General permission is not granted.";
pub(crate) const AUTHORITY_GRANT: &str = "Grant general permission";
pub(crate) const AUTHORITY_REVOKE: &str = "Remove general permission";
pub(crate) const AUTHORITY_DENIALS: &str = "Explicit denials";
pub(crate) const AUTHORITY_NO_DENIALS: &str = "No explicit denials.";
pub(crate) const AUTHORITY_ADD: &str = "Deny";
pub(crate) const AUTHORITY_REMOVE: &str = "Remove denial";
pub(crate) const AUTHORITY_CHOICES: &str = "Deny by project, ticket or flow";
pub(crate) const AUTHORITY_SAVING: &str = "Saving local authority…";
pub(crate) const AUTHORITY_SAVED: &str = "Local authority saved.";
pub(crate) fn authority_project(name: &str, id: &str) -> String {
    format!("Project: {name} ({id})")
}
pub(crate) fn authority_ticket(name: &str, id: &str) -> String {
    format!("Ticket: {name} ({id})")
}
pub(crate) fn authority_flow(name: &str, id: &str, stage: u32) -> String {
    format!("Flow: {name} ({id}), stage {stage}")
}
pub(crate) fn authority_project_id(id: &str) -> String {
    format!("Project: {id}")
}
pub(crate) fn authority_ticket_id(id: &str) -> String {
    format!("Ticket: {id}")
}
pub(crate) fn authority_flow_id(id: &str, stage: u32) -> String {
    format!("Flow: {id}, stage {stage}")
}
pub(crate) const PASSPHRASE: &str = "Passphrase";
pub(crate) const MECHANISM_NAME: &str = "Mechanism name";
pub(crate) const MECHANISMS_TITLE: &str = "Unlock mechanisms";
pub(crate) const NO_MECHANISMS: &str =
    "No unlock mechanism is set. Add a passphrase or security key to protect the root.";
pub(crate) const ONE_MECHANISM_WARNING: &str =
    "Only one unlock mechanism remains. Add another so the root stays recoverable.";
pub(crate) const LAST_MECHANISM_WARNING: &str = "Removing the last mechanism returns the root to unencrypted storage; removal is refused when another machine is paired.";
pub(crate) const UNLOCK: &str = "Unlock";
pub(crate) const LOCK: &str = "Lock";
pub(crate) const REMOVE: &str = "Remove";
pub(crate) const UNLOCK_NEEDED: &str = "Unlock the root to add or remove mechanisms.";
pub(crate) const ADD_PASSPHRASE: &str = "Add passphrase";
pub(crate) const ADD_FIDO: &str = "Add FIDO2 key";
pub(crate) const PASSWORD_KIND: &str = "Passphrase";
pub(crate) const FIDO_KIND: &str = "FIDO2 key";
pub(crate) const FIDO_PIN: &str = "Security key PIN (optional)";
pub(crate) const FIDO_HINT: &str =
    "Use a FIDO2 key supporting hmac-secret; unsupported keys cannot be added. Touch the key when prompted.";

pub(crate) fn key_fingerprint(hex: &str) -> String {
    format!("Fingerprint {hex}")
}
