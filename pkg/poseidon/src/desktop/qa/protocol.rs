//! Typed JSON-line messages between `yach qa` commands and the session.

use std::path::PathBuf;

use clap::ValueEnum;
use gpui::MouseButton;
use serde::{Deserialize, Serialize};

/// Mouse button named on the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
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
#[derive(Debug, PartialEq, Deserialize, Serialize)]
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
    Wait {
        ms: u64,
    },
    Capture {
        path: PathBuf,
        delay_ms: u64,
    },
    RecordStart {
        path: PathBuf,
        fps: u32,
    },
    RecordStop,
    Stop,
}

/// The session's answer to a [`Request`].
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) enum Reply {
    Done,
    Captured { path: PathBuf, width: u32, height: u32 },
    Recorded { path: PathBuf, frames: u64 },
    Failed(String),
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Button, Reply, Request};

    #[test]
    fn request_and_reply_round_trip_as_json_lines() {
        let requests = [
            Request::Wait { ms: 1500 },
            Request::Click {
                x: 420.5,
                y: 128.0,
                button: Button::Left,
            },
            Request::RecordStart {
                path: PathBuf::from("/tmp/clip.mp4"),
                fps: 24,
            },
            Request::RecordStop,
        ];
        for request in requests {
            let encoded = serde_json::to_string(&request).expect("request serializes");
            let decoded: Request = serde_json::from_str(&encoded).expect("request deserializes");
            assert_eq!(decoded, request);
        }

        let reply = Reply::Recorded {
            path: PathBuf::from("/tmp/clip.mp4"),
            frames: 360,
        };
        let encoded = serde_json::to_string(&reply).expect("reply serializes");
        let decoded: Reply = serde_json::from_str(&encoded).expect("reply deserializes");
        assert_eq!(decoded, reply);
    }
}
