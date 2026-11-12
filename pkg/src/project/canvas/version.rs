use serde::{Deserialize, Serialize};

use super::blocks::{CanvasError, CanvasErrorKind, CanvasErrorReason};

/// Current Rhai-to-canvas contract version.
pub(crate) const CURRENT_CANVAS_VERSION: i64 = 2;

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
        0 | 1 => set.version = CURRENT_CANVAS_VERSION,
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

#[cfg(test)]
mod tests {
    use super::{CURRENT_CANVAS_VERSION, CanvasScript, CanvasScriptSet, upgrade_script_set};

    #[test]
    fn upgrades_old_versions_without_rewriting_sources() {
        for version in [0, 1, 2] {
            let set = CanvasScriptSet {
                version,
                scripts: vec![CanvasScript {
                    id: "flows.page".into(),
                    source: "canvas([])".into(),
                }],
            };
            let upgraded = upgrade_script_set(set).unwrap();
            assert_eq!(upgraded.version, CURRENT_CANVAS_VERSION);
            assert_eq!(upgraded.scripts[0].source, "canvas([])");
        }
        assert!(
            upgrade_script_set(CanvasScriptSet {
                version: 3,
                scripts: vec![]
            })
            .is_err()
        );
        assert!(
            upgrade_script_set(CanvasScriptSet {
                version: -1,
                scripts: vec![]
            })
            .is_err()
        );
    }
}
