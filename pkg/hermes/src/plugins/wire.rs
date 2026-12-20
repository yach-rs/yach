//! Host-internal messages for the ticket plan's “Plugin wire interface plan”.
//! JSON key names are the camelCase of the Rust field names.

use std::io::{self, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

use crate::labels;

/// Current plugin protocol version.
pub(super) const PROTOCOL_VERSION: u32 = 1;
/// Maximum line length in bytes, including the terminating newline.
pub(super) const MAX_LINE: usize = 256 * 1024;

/// An invalid or oversized protocol line.
#[derive(Debug, Error)]
pub(super) enum WireError {
    /// The encoded line exceeded the limit.
    #[error("{}", labels::WIRE_OVERSIZED)]
    Oversized,
    /// JSON could not be encoded or decoded.
    #[error("{}", labels::WIRE_INVALID)]
    Invalid,
}

/// Encode one bounded JSON line, including its newline.
pub(super) fn encode_line<T: Serialize>(value: &T) -> Result<String, WireError> {
    struct Limited(Vec<u8>);
    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > (MAX_LINE - 1).saturating_sub(self.0.len()) {
                return Err(io::Error::other(labels::LINE_EXCEEDS_LIMIT));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut output = Limited(Vec::new());
    serde_json::to_writer(&mut output, value).map_err(|error| {
        if error.is_io() {
            WireError::Oversized
        } else {
            WireError::Invalid
        }
    })?;
    output.0.push(b'\n');
    String::from_utf8(output.0).map_err(|_| WireError::Invalid)
}

/// Decode one bounded JSON line.
pub(super) fn decode_line<T: DeserializeOwned>(line: &str) -> Result<T, WireError> {
    if line.len() > MAX_LINE {
        return Err(WireError::Oversized);
    }
    serde_json::from_str(line).map_err(|_| WireError::Invalid)
}

/// Source of a command invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Menu,
    Palette,
    Slash,
    Mobile,
}

/// Messages sent to a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum HostMessage {
    Initialize {
        protocol: u32,
        host: String,
    },
    AttachSession {
        session: String,
        harness: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acp_session_id: Option<String>,
    },
    DetachSession {
        session: String,
    },
    InvokeCommand {
        session: String,
        command: String,
        origin: Origin,
        request: u64,
    },
    InvokeAction {
        session: String,
        action: String,
        path: Vec<String>,
        request: u64,
    },
}

/// Messages received from a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum PluginMessage {
    Ready {
        protocol: u32,
        id: String,
        name: String,
        harnesses: Vec<String>,
    },
    Space {
        session: String,
        nodes: Vec<SpaceNode>,
    },
    Commands {
        session: String,
        commands: Vec<CommandDescriptor>,
    },
    Claims {
        session: String,
        claims: Vec<WireClaim>,
    },
    Notify {
        session: Option<String>,
        title: String,
        body: String,
    },
    Result {
        request: u64,
        ok: bool,
        message: Option<String>,
        forward: Option<WireForward>,
    },
}

/// An explicit request to invoke the original harness command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WireForward {
    pub harness_command: String,
}

/// A plugin command's claim on a harness command identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WireClaim {
    pub command: String,
    pub harness_command: String,
}

/// A command and its optional choice tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandDescriptor {
    pub id: String,
    pub label: String,
    pub slash: String,
    pub choice: Option<ChoiceLayer>,
    /// Theme color for the command's sidebar icon, when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<PluginColor>,
}

/// One layer of a plugin command's choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceLayer {
    pub title: String,
    pub options: Vec<ChoiceOption>,
}

/// An option may lead to another layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub marked: bool,
    pub next: Option<ChoiceLayer>,
}

/// A native-rendered plugin space node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SpaceNode {
    Section {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<PluginColor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_color: Option<PluginColor>,
        collapsible: bool,
        collapsed: bool,
        children: Vec<SpaceNode>,
    },
    Text {
        text: String,
        tone: Tone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<PluginColor>,
    },
    Row {
        label: String,
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<PluginColor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail_color: Option<PluginColor>,
    },
    Action {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<PluginColor>,
    },
}

/// A named palette color resolved by the client against its active theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginColor {
    Cyan,
    Violet,
    Yellow,
    Blue,
    Orange,
    Magenta,
    Red,
    Sky,
    Text,
    Muted,
    Green,
}

/// Semantic text tone, not a plugin-selected color.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    Normal,
    Muted,
    Error,
}

#[cfg(test)]
mod tests {
    use super::{HostMessage, MAX_LINE, PluginColor, SpaceNode, WireError, decode_line, encode_line};

    #[test]
    fn attach_session_keeps_native_id_separate_from_routing_id() {
        let json = r#"{"type":"attachSession","session":"chat","harness":"opencode","acpSessionId":"ses_native"}"#;
        let message = HostMessage::AttachSession {
            session: "chat".into(),
            harness: "opencode".into(),
            acp_session_id: Some("ses_native".into()),
        };
        assert_eq!(encode_line(&message).unwrap().trim_end(), json);
        assert_eq!(decode_line::<HostMessage>(json).unwrap(), message);
        let legacy = r#"{"type":"attachSession","session":"chat","harness":"opencode"}"#;
        let message = decode_line::<HostMessage>(legacy).unwrap();
        assert!(matches!(
            message,
            HostMessage::AttachSession {
                acp_session_id: None,
                ..
            }
        ));
        assert_eq!(encode_line(&message).unwrap().trim_end(), legacy);
    }

    #[test]
    fn wire_limit_includes_newline() {
        let fitting = "x".repeat(MAX_LINE - 3);
        let line = encode_line(&fitting).unwrap();
        assert_eq!(line.len(), MAX_LINE);
        assert_eq!(decode_line::<String>(&line).unwrap(), fitting);
        assert!(matches!(
            encode_line(&"x".repeat(MAX_LINE - 2)),
            Err(WireError::Oversized)
        ));
        assert!(matches!(
            decode_line::<String>(&(line + " ")),
            Err(WireError::Oversized)
        ));
    }

    #[test]
    fn malformed_json_is_invalid() {
        assert!(matches!(decode_line::<String>("{\n"), Err(WireError::Invalid)));
    }

    #[test]
    fn sidebar_colors_use_named_roles_and_old_rows_keep_their_defaults() {
        let row = r#"{"type":"row","label":"Planner","detail":"Fast","color":"violet","detailColor":"muted"}"#;
        let decoded = decode_line::<SpaceNode>(row).unwrap();
        assert!(matches!(
            decoded,
            SpaceNode::Row {
                color: Some(PluginColor::Violet),
                detail_color: Some(PluginColor::Muted),
                ..
            }
        ));
        assert_eq!(encode_line(&decoded).unwrap().trim_end(), row);

        let old_row = r#"{"type":"row","label":"Planner","detail":"Fast"}"#;
        let decoded = decode_line::<SpaceNode>(old_row).unwrap();
        assert_eq!(encode_line(&decoded).unwrap().trim_end(), old_row);
        assert!(decode_line::<SpaceNode>(&row.replace("violet", "#abc123")).is_err());
    }
}
