pub(crate) const GATE_DATABASE_FAILED: &str = "Could not open Gate storage.";
pub(crate) const GATE_QUERY_FAILED: &str = "Could not read or write gate decisions.";
pub(crate) const GATE_JSON_FAILED: &str = "Could not process Gate data.";
pub(crate) const GATE_DISPATCH_CONTEXT_INVALID: &str = "The Gate request context is invalid.";
pub(crate) const GATE_AUTHENTICATION_FAILED: &str = "Gate request authentication failed.";
pub(crate) const GATE_CHANNEL_SEND_FAILED: &str = "Could not deliver the Gate request.";
pub(crate) const GATE_CHANNEL_RECEIVE_FAILED: &str = "Could not receive the Gate response.";
pub(crate) const GATE_DECISION_BASIS_MISMATCH: &str = "The approval basis does not match this ticket stage.";
pub(crate) const GATE_DECISION_EXECUTION_MISMATCH: &str =
    "The recorded approval belongs to a different stage execution.";
pub(crate) const GATE_SERVICE_REQUIRED: &str = "The Gate decision service is unavailable.";
pub(crate) const GATE_CONFIG_DIRECTORY_REQUIRED: &str = "Gate requires the application configuration directory.";
pub(crate) const GATE_SERVICE_PUBLISH_FAILED: &str = "The Gate decision service could not be published.";
pub(crate) const GATE_STAGE_NUMBER_INVALID: &str = "The gate stage number must be positive.";
pub(crate) const GATE_CLOCK_UNAVAILABLE: &str = "Could not read the system clock for the gate decision.";
pub(crate) const GATE_STORED_DECISION_INVALID: &str = "Gate storage contains an unknown decision kind.";
pub(crate) const GATE_STORED_SIGNER_INVALID: &str = "Gate storage contains an unknown signer.";
pub(crate) const GATE_AGENT_NOT_AUTHORIZED: &str = "The agent is not authorized to decide this gate.";
pub(crate) const GATE_SONYA_SCOPE_INVALID: &str =
    "Sonya authority needs a non-empty project, ticket, or positive stage identifier.";
pub(crate) const GATE_STORED_AUTHORITY_INVALID: &str = "Gate storage contains an unknown Sonya authority scope.";
pub(crate) const GATE_SONYA_AUTHORIZATION_UNAVAILABLE: &str =
    "Sonya policy changes need trusted root authorization, which is not available yet.";

pub(crate) fn gate_unexpected_response(expected: &str, actual: &str) -> String {
    format!("Gate expected {expected}, but received {actual}.")
}
