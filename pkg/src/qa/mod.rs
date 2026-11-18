//! Developer QA harness: drives Yach's real UI in GPUI's headless app context.
//!
//! This module is developer tooling built only with the `qa` feature. Its text is not
//! application display text, so it stays inline rather than in the label catalog.
#![expect(
    clippy::disallowed_macros,
    reason = "QA tooling text is developer output, not application display text"
)]

mod client;
mod profiles;
mod protocol;
mod session;

use std::path::PathBuf;

use clap::{Args, Subcommand};
use thiserror::Error;

use crate::utils::error::YachError;

use profiles::Profile;
use protocol::{Button, Request};

/// Help text for the `qa` subcommand.
pub(crate) const ABOUT: &str = "Drive a headless QA session of Yach's interface";

/// Arguments for `yach qa`.
#[derive(Args)]
pub struct QaCommand {
    /// Session directory name under `.tmp/sessions/`.
    #[arg(long, env = "SESSION_DIR")]
    session: String,
    #[command(subcommand)]
    action: QaAction,
}

#[derive(Subcommand)]
enum QaAction {
    /// Start a session and wait until its first frame is drawn.
    Start {
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        /// State to seed before the window opens; omit to start at onboarding.
        #[arg(long, value_enum)]
        profile: Option<Profile>,
    },
    /// Stop the session and wait for its cleanup.
    Stop,
    /// Move the pointer to window pixels X, Y.
    Move { x: f32, y: f32 },
    /// Click at window pixels X, Y.
    Click {
        x: f32,
        y: f32,
        #[arg(long, value_enum, default_value_t = Button::Left)]
        button: Button,
    },
    /// Press space-separated keystrokes, for example `secondary-, escape`.
    Key { keys: String },
    /// Type text into the focused input.
    Type { text: String },
    /// Save a screenshot under the session's `screenshots/` directory.
    Capture {
        #[arg(long, default_value = "capture")]
        label: String,
        /// Simulated milliseconds to advance before capturing.
        #[arg(long, default_value_t = 0)]
        delay_ms: u64,
    },
    /// Run the session process (spawned by `start`).
    #[command(hide = true)]
    Session {
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum)]
        profile: Option<Profile>,
    },
}

/// Failures of the QA harness.
#[derive(Debug, Error)]
pub enum QaError {
    /// A protocol message could not be encoded or decoded.
    #[error("QA protocol message is malformed: {0}")]
    Protocol(#[from] serde_json::Error),
    /// The session name is not a single directory name.
    #[error("QA session name must be one directory name: {0}")]
    InvalidSession(String),
    /// A session already answers on this socket.
    #[error("a QA session is already running at {0}")]
    AlreadyRunning(PathBuf),
    /// No session answers on this socket.
    #[error("no QA session is running at {0}; start one with `yach qa start`")]
    NotRunning(PathBuf),
    /// The session process exited or did not become ready.
    #[error("QA session did not become ready; see {0}")]
    StartFailed(PathBuf),
    /// The session did not finish its cleanup in time.
    #[error("QA session did not stop within 30 seconds")]
    StopTimeout,
    /// The session rejected a request.
    #[error("QA session error: {0}")]
    Session(String),
}

/// Runs a `yach qa` command.
pub fn run_qa(command: QaCommand, verbose: bool) -> Result<(), YachError> {
    let paths = client::SessionPaths::new(&command.session)?;
    match command.action {
        QaAction::Start { width, height, profile } => client::start(&paths, width, height, profile, verbose),
        QaAction::Session { width, height, profile } => session::run(&paths, width, height, profile, verbose),
        QaAction::Stop => client::stop(&paths),
        QaAction::Move { x, y } => client::request(&paths, Request::Move { x, y }),
        QaAction::Click { x, y, button } => client::request(&paths, Request::Click { x, y, button }),
        QaAction::Key { keys } => client::request(&paths, Request::Key { keys }),
        QaAction::Type { text } => client::request(&paths, Request::Type { text }),
        QaAction::Capture { label, delay_ms } => client::capture(&paths, &label, delay_ms),
    }
}
