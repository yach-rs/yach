pub(crate) const AUTH_SERVICE_REQUIRED: &str = "Auth sudo service must be published";
pub(crate) const BUS_SERVICE_REQUIRED: &str = "Bus sudo service must be published";
pub(crate) const CONFIG_SERVICE_REQUIRED: &str = "Config registration service must be published";
pub(crate) const DISCUSS_SERVICE_REQUIRED: &str = "Discuss streaming service must be published";
pub(crate) const PROJECT_SERVICE_REQUIRED: &str = "Project sudo service must be published";
pub(crate) const DOMAIN_UPDATES_INCOMPLETE: &str =
    "Some updates were missed; displayed information may be out of date.";
pub(crate) const DOMAIN_UPDATES_CLOSED: &str = "Updates are unavailable.";
pub(crate) const DEFAULT_JJ_AUTHOR_NAME_VALID: &str = "valid default jj author name";
pub(crate) const DEFAULT_JJ_AUTHOR_EMAIL_VALID: &str = "valid default jj author email";
pub(crate) const DEFAULT_JJ_SETTINGS_VALID: &str = "app-owned default jj settings are valid";
pub(crate) const VERSION_BEFORE_RUNTIME: &str = "version exits before runtime startup";
#[cfg(feature = "qa")]
pub(crate) const QA_BEFORE_RUNTIME: &str = "qa commands are dispatched before runtime startup";
