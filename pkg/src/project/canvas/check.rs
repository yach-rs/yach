use serde::{Deserialize, Serialize};

use super::blocks::{CanvasError, CanvasErrorKind, CanvasErrorReason};
use super::builtins::CanvasBuiltins;
use super::engine::{CanvasEngine, evaluate_script};
use super::version::{CanvasScriptSet, upgrade_script_set};
use crate::application_ui::labels::canvas as labels;

/// Explicit context and slot values against which an upload is checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CanvasCheckContext {
    pub name: String,
    pub builtins: CanvasBuiltins,
}

/// Script-set refusal includes the exact representative context and source location.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[error("{}", labels::check_refusal(.script, .context, .reason))]
pub(crate) struct CanvasCheckRefusal {
    pub script: String,
    pub context: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    #[source]
    pub reason: Box<CanvasErrorReason>,
    pub kind: CanvasErrorKind,
}

/// Checks version, compilation, one bounded evaluation, and the resulting block tree.
pub(crate) fn check_script_set(
    engine: &CanvasEngine,
    set: &CanvasScriptSet,
    context: &CanvasCheckContext,
) -> Result<(), CanvasCheckRefusal> {
    let set = upgrade_script_set(set.clone()).map_err(|error| refusal(error, &context.name))?;
    for slot in context.builtins.ticket.fields.iter().flatten() {
        validate_slot_value(&slot.name, &slot.schema, &slot.value).map_err(|error| refusal(error, &context.name))?;
    }
    for script in &set.scripts {
        evaluate_script(engine, &script.id, &script.source, &context.builtins)
            .map_err(|error| refusal(error, &context.name))?;
    }
    Ok(())
}

/// Validates a supplied ticket field against its stored JSON Schema.
pub(crate) fn validate_slot_value(
    slot_name: &str,
    schema: &serde_json::Value,
    value: &serde_json::Value,
) -> Result<(), CanvasError> {
    let validator = jsonschema::validator_for(schema).map_err(|error| schema_error(slot_name, error.to_string()))?;
    validator
        .validate(value)
        .map_err(|error| schema_error(slot_name, error.to_string()))
}

fn schema_error(slot_name: &str, reason: String) -> CanvasError {
    CanvasError {
        script: "ticket.fields".to_owned(),
        line: None,
        column: None,
        reason: CanvasErrorReason::Schema {
            slot: slot_name.to_owned(),
            reason,
        },
        kind: CanvasErrorKind::Schema,
    }
}

fn refusal(error: CanvasError, context: &str) -> CanvasCheckRefusal {
    CanvasCheckRefusal {
        script: error.script,
        context: context.to_owned(),
        line: error.line,
        column: error.column,
        reason: Box::new(error.reason),
        kind: error.kind,
    }
}
