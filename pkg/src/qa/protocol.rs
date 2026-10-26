//! Typed JSON-line messages between `yach qa` commands and the session.

use std::path::PathBuf;

use clap::ValueEnum;
use gpui::MouseButton;
use serde::{Deserialize, Serialize};

/// Mouse button named on the command line.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, ValueEnum)]
pub(super) enum Button {
    Left,
    Right,
    Middle,
}

impl From<Button> for MouseButton {
    fn from(button: Button) -> Self {
        match button {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        }
    }
}

/// One request to the session; each receives exactly one [`Reply`].
#[derive(Debug, Deserialize, Serialize)]
pub(super) enum Request {
    /// Answers once the first frame has been drawn.
    Ping,
    Move {
        x: f32,
        y: f32,
    },
    Click {
        x: f32,
        y: f32,
        button: Button,
    },
    Key {
        keys: String,
    },
    Type {
        text: String,
    },
    Capture {
        path: PathBuf,
        delay_ms: u64,
    },
    Stop,
}

/// The session's answer to a [`Request`].
#[derive(Debug, Deserialize, Serialize)]
pub(super) enum Reply {
    Done,
    Captured { path: PathBuf, width: u32, height: u32 },
    Failed(String),
}
