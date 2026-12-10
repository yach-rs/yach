pub(crate) const APP_NAME: &str = "Yach";
pub(crate) const LAUNCH_TITLE: &str = "Getting your workspace ready";
pub(crate) const STEP_SERVICES: &str = "Starting Yach's services";
pub(crate) const SERVICES_FAILED: &str = "Yach's services could not start.";
pub(crate) const STEP_PROFILE: &str = "Opening your profile";
pub(crate) const STEP_KEYS: &str = "Checking your keys";
pub(crate) const STEP_SONYA: &str = "Starting Sonya";
pub(crate) const STEP_WELCOME: &str = "Opening the welcome chat";
pub(crate) const STEP_PROJECTS: &str = "Loading your projects";
pub(crate) const ON_PROVIDER: &str = "on";
pub(crate) const WELCOME_OPENING: &str = "Hi Sonya, let's get started.";
pub(crate) const PROJECT_LIST_UNAVAILABLE: &str = "Couldn't load projects. Try again.";
/// The onboarding chat's fixed name; provider-suggested titles never replace it.
pub(crate) const LOAD_FAILED: &str = "Couldn't load your setup. Try again.";
pub(crate) const CHANGE_PROVIDER: &str = "Choose another provider";
pub(crate) const PROVIDER_PENDING: &str = "Provider setup is not available yet.";
pub(crate) const WELCOME_PENDING: &str = "Welcome is not available yet.";
pub(crate) const PROVIDER_TITLE: &str = "Choose a provider";
pub(crate) const PROVIDER_DISCOVERY_FAILED: &str = "Couldn't complete provider discovery. Try again.";
pub(crate) const PROVIDER_NONE: &str = "No available providers were found.";
pub(crate) const PROVIDER_SAVING: &str = "Saving your provider…";
pub(crate) const PROVIDER_SAVE_FAILED: &str = "Couldn't save your provider. Choose a provider to try again.";
pub(crate) const PROVIDER_SELECTED: &str = "Selected provider:";
pub(crate) fn provider_failed(name: &str, reason: &str) -> String {
    format!("{name} couldn't start: {reason}")
}
pub(crate) const PASSPHRASE_TITLE: &str = "Protect your identity with a password";
pub(crate) const PASSPHRASE_EXPLAIN: &str = "A password encrypts this machine's copy of your identity, and you enter it to unlock Yach. Pairing another machine needs one.";
pub(crate) const PASSPHRASE_FIELD: &str = "Password";
pub(crate) const PASSPHRASE_CONFIRM_FIELD: &str = "Confirm password";
pub(crate) const PASSPHRASE_SET: &str = "Set password";
pub(crate) const PASSPHRASE_SKIP: &str = "Skip for now";
pub(crate) const PASSPHRASE_SKIP_GUIDANCE: &str = "Without a password, this machine keeps an unencrypted identity and can't pair with other machines. Set a password in Settings to enable pairing.";
pub(crate) const PASSPHRASE_EMPTY: &str = "Enter a password.";
pub(crate) const PASSPHRASE_MISMATCH: &str = "The passwords don't match.";
pub(crate) const PASSPHRASE_WORKING: &str = "Checking your password…";
pub(crate) const PASSPHRASE_UNLOCK_TITLE: &str = "Unlock Yach";
pub(crate) const KEY_CHECK_STEP: &str = "Check security key";
pub(crate) const KEY_CHECKING: &str = "Checking your security key…";
pub(crate) const KEY_PIN: &str = "Security key PIN";
pub(crate) const KEY_PIN_EMPTY: &str = "Enter your security key PIN.";
pub(crate) const KEY_PIN_NOT_SET: &str = "Set a PIN on your security key, then try again.";
pub(crate) const KEY_UNAVAILABLE: &str = "Couldn't check your security key.";
pub(crate) const KEY_RETRY: &str = "Check again";
pub(crate) const CHANGE_UNLOCK_METHOD: &str = "Choose another way to unlock";

pub(crate) fn touch_key(name: &str) -> String {
    format!("Touch your {name} security key.")
}
pub(crate) const PASSPHRASE_UNLOCK: &str = "Unlock";
pub(crate) const PASSPHRASE_FAILED: &str = "Couldn't complete the password step. Try again.";
pub(crate) const PASSPHRASE_STATUS_UNAVAILABLE: &str = "Couldn't read this machine's identity state. Try again.";
pub(crate) const PASSPHRASE_PENDING: &str = "Password setup is not available yet.";
