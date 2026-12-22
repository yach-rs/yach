//! Shared payloads for paired-host calls and terminal feeds.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum accepted terminal width in cells.
pub const MAX_TERMINAL_COLUMNS: u16 = 80;
/// Maximum accepted terminal height in cells.
pub const MAX_TERMINAL_ROWS: u16 = 24;
/// Maximum UTF-8 bytes carried for one terminal cell.
pub const MAX_TERMINAL_CELL_BYTES: usize = 16;
/// Maximum encoded snapshot size, leaving room for feed framing.
pub const MAX_TERMINAL_SNAPSHOT_BYTES: usize = 480 * 1024;
/// Maximum UTF-8 text bytes in one terminal input call.
pub const MAX_TERMINAL_INPUT_BYTES: usize = 16 * 1024;
/// Maximum ordered items in one terminal input call.
pub const MAX_TERMINAL_INPUT_ITEMS: usize = 256;

/// Terminal grid dimensions in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
}

/// Text attributes and optional indexed colors from the sixteen basic slots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalStyle {
    pub foreground: Option<u8>,
    pub background: Option<u8>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub dim: bool,
}

/// Adjacent cells with the same style, represented as one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRun {
    pub text: String,
    pub style: TerminalStyle,
}

/// The styled runs in one terminal row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRow {
    pub runs: Vec<TerminalRun>,
}

/// Shape of the host terminal's cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalCursorShape {
    Block,
    Bar,
    Underline,
}

/// The host terminal's cursor position, visibility and shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalCursor {
    pub row: u16,
    pub column: u16,
    pub shown: bool,
    pub shape: TerminalCursorShape,
}

/// A compact whole-screen snapshot including the host cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSnapshot {
    pub size: TerminalSize,
    pub rows: Vec<TerminalRow>,
    pub cursor: TerminalCursor,
}

/// A named key encoded by the host rather than sent as terminal bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalNamedKey {
    Return,
    Enter,
    Escape,
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
}

/// One item in the ordered sequence of text and named keys typed by the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalInputItem {
    Text(String),
    Key(TerminalNamedKey),
}

/// A scope named by the client; the host resolves its provider and launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScopeSelection {
    Project { project_id: String },
    Application,
}

/// Opaque identity of one application run.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TerminalAppRun(pub String);

impl TerminalAppRun {
    /// Create an identity for a new application run.
    pub fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    /// Whether both identities name the same application run.
    pub fn same_run(&self, other: &TerminalAppRun) -> bool {
        self.0 == other.0
    }
}

impl Default for TerminalAppRun {
    fn default() -> Self {
        Self::new()
    }
}

/// Opaque identity of a host terminal session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TerminalSessionId(pub String);

/// Why a terminal request was refused, without display text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalRefusal {
    Capacity,
    NotOwned,
    Ended,
    Unavailable,
    NotSupported,
    GridOutOfBounds { max_columns: u16, max_rows: u16 },
    SnapshotTooLarge,
}

/// One entry in a repository directory listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
}

/// Why a repository path or folder is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepositoryUnavailable {
    NotFound,
    NotEligible,
    NotADirectory,
    Excluded,
}

/// A project's link to a build and its pinned and pending revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildLinkSummary {
    pub id: String,
    pub project_id: String,
    pub revision: i64,
    pub pending_revision: Option<i64>,
    pub pending_reason: Option<String>,
}

/// Independent feature flags for the host's project, conversation and build calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostFeatures {
    pub project: bool,
    pub scope_sessions: bool,
    pub builds: bool,
    pub machine_names: bool,
}

#[cfg(test)]
mod tests {
    use super::{
        TerminalAppRun, TerminalCursor, TerminalCursorShape, TerminalRow, TerminalRun, TerminalSize, TerminalSnapshot,
        TerminalStyle,
    };

    #[test]
    fn same_run_compares_identity_strings() {
        let run = TerminalAppRun("one".into());
        assert!(run.same_run(&TerminalAppRun("one".into())));
        assert!(!run.same_run(&TerminalAppRun("two".into())));
        assert!(!TerminalAppRun::new().same_run(&TerminalAppRun::new()));
    }

    #[test]
    fn snapshot_round_trip_preserves_cursor() {
        let snapshot = TerminalSnapshot {
            size: TerminalSize { columns: 80, rows: 24 },
            rows: vec![TerminalRow {
                runs: vec![TerminalRun {
                    text: "hello".into(),
                    style: TerminalStyle {
                        bold: true,
                        foreground: Some(3),
                        ..TerminalStyle::default()
                    },
                }],
            }],
            cursor: TerminalCursor {
                row: 7,
                column: 12,
                shown: true,
                shape: TerminalCursorShape::Bar,
            },
        };
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        let decoded: TerminalSnapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, snapshot);
        assert_eq!(
            decoded.cursor,
            TerminalCursor {
                row: 7,
                column: 12,
                shown: true,
                shape: TerminalCursorShape::Bar,
            }
        );
    }
}
