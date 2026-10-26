pub(crate) const AUTH_SERVICE_REQUIRED: &str = "Auth sudo service must be published";
pub(crate) const BUS_SERVICE_REQUIRED: &str = "Bus sudo service must be published";
pub(crate) const CONFIG_SERVICE_REQUIRED: &str = "Config registration service must be published";
pub(crate) const DISCUSS_SERVICE_REQUIRED: &str = "Discuss streaming service must be published";
pub(crate) const VERSION_BEFORE_RUNTIME: &str = "version exits before runtime startup";
#[cfg(feature = "qa")]
pub(crate) const QA_BEFORE_RUNTIME: &str = "qa commands are dispatched before runtime startup";
