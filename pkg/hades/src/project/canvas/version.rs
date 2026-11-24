use serde::{Deserialize, Serialize};

use super::blocks::{CanvasError, CanvasErrorKind, CanvasErrorReason};

/// Current Rhai-to-canvas contract version.
pub(crate) const CURRENT_CANVAS_VERSION: i64 = 4;

/// Archived capture contracts; kept as their own identities and never rewritten to the current version.
/// Version 3 still carried the ticket Flows and River canvases, now native.
const ARCHIVED_CANVAS_VERSIONS: [i64; 2] = [2, 3];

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

/// Validates supported contract versions. Accepted sets are returned unchanged; no version is rewritten.
pub(crate) fn upgrade_script_set(set: CanvasScriptSet) -> Result<CanvasScriptSet, CanvasError> {
    match set.version {
        CURRENT_CANVAS_VERSION => Ok(set),
        archived if ARCHIVED_CANVAS_VERSIONS.contains(&archived) => Ok(set),
        future if future > CURRENT_CANVAS_VERSION => Err(version_error(
            CanvasErrorKind::UnknownFutureVersion,
            CanvasErrorReason::FutureVersion,
        )),
        _ => Err(version_error(
            CanvasErrorKind::InvalidVersion,
            CanvasErrorReason::InvalidVersion,
        )),
    }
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

#[cfg(test)]
mod tests {
    use super::{CURRENT_CANVAS_VERSION, CanvasScript, CanvasScriptSet, upgrade_script_set};

    #[test]
    fn accepts_archived_and_current_versions_without_rewriting_sources() {
        for version in [2, 3, CURRENT_CANVAS_VERSION] {
            let set = CanvasScriptSet {
                version,
                scripts: vec![CanvasScript {
                    id: "context.page".into(),
                    source: "canvas([])".into(),
                }],
            };
            let accepted = upgrade_script_set(set).unwrap();
            assert_eq!(accepted.version, version);
            assert_eq!(accepted.scripts[0].source, "canvas([])");
        }
        for version in [0, 1, 5, -1] {
            assert!(
                upgrade_script_set(CanvasScriptSet {
                    version,
                    scripts: vec![]
                })
                .is_err()
            );
        }
    }
}
