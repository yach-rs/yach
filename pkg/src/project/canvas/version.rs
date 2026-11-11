use serde::{Deserialize, Serialize};

use super::blocks::{CanvasError, CanvasErrorKind, CanvasErrorReason};

/// Current Rhai-to-canvas contract version.
pub(crate) const CURRENT_CANVAS_VERSION: i64 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CanvasScript {
    pub id: String,
    pub source: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CanvasScriptSet {
    pub version: i64,
    pub scripts: Vec<CanvasScript>,
}

/// Upgrades supported older script-set declarations without rewriting script text.
pub(crate) fn upgrade_script_set(mut set: CanvasScriptSet) -> Result<CanvasScriptSet, CanvasError> {
    match set.version {
        0 => set.version = CURRENT_CANVAS_VERSION,
        CURRENT_CANVAS_VERSION => {}
        future if future > CURRENT_CANVAS_VERSION => {
            return Err(version_error(
                CanvasErrorKind::UnknownFutureVersion,
                CanvasErrorReason::FutureVersion,
            ));
        }
        _ => {
            return Err(version_error(
                CanvasErrorKind::InvalidVersion,
                CanvasErrorReason::InvalidVersion,
            ));
        }
    }
    Ok(set)
}

fn version_error(kind: CanvasErrorKind, reason: CanvasErrorReason) -> CanvasError {
    CanvasError {
        script: String::new(),
        line: None,
        column: None,
        reason,
        kind,
    }
}
