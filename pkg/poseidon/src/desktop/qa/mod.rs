//! Developer QA harness: drives Yach's real UI in GPUI's headless app context.
//!
//! This module is developer tooling built only with the `qa` feature. Its text is not
//! application display text, so it stays inline rather than in the label catalog.
#![expect(
    clippy::disallowed_macros,
    reason = "QA tooling text is developer output, not application display text"
)]

mod agent;
mod client;
mod full;
mod profiles;
mod protocol;
mod recorder;
mod session;
mod showcase;

use std::path::PathBuf;

use clap::{Args, Subcommand};
use hades::utils::error::YachError;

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
    /// Advance real and simulated time while recording or waiting for background work.
    Wait {
        #[arg(long)]
        ms: u64,
    },
    /// Save a screenshot under the session's `screenshots/` directory.
    Capture {
        #[arg(long, default_value = "capture")]
        label: String,
        /// Simulated milliseconds to advance before capturing.
        #[arg(long, default_value_t = 0)]
        delay_ms: u64,
    },
    /// Begin recording H.264 MP4 frames from the headless window.
    RecordStart {
        #[arg(long, default_value = "clip")]
        label: String,
        /// Optional destination `.mp4` path; defaults to `.tmp/sessions/<session>/clips/`.
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 24)]
        fps: u32,
    },
    /// Finalize the active MP4 recording.
    RecordStop,
    /// Serve the scripted Showcase agent over ACP stdio (launched by Corv as a provider).
    #[command(hide = true)]
    Agent,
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

/// Runs a `yach qa` command.
pub fn run_qa(command: QaCommand, data_dir: Option<PathBuf>, verbose: bool) -> Result<(), YachError> {
    let paths = || client::SessionPaths::new(&command.session, data_dir.clone());
    match command.action {
        QaAction::Agent => agent::run(),
        QaAction::Start { width, height, profile } => client::start(&paths()?, width, height, profile, verbose),
        QaAction::Session { width, height, profile } => session::run(&paths()?, width, height, profile, verbose),
        QaAction::Stop => client::stop(&paths()?),
        QaAction::Move { x, y } => client::request(&paths()?, Request::Move { x, y }),
        QaAction::Click { x, y, button } => client::request(&paths()?, Request::Click { x, y, button }),
        QaAction::Key { keys } => client::request(&paths()?, Request::Key { keys }),
        QaAction::Type { text } => client::request(&paths()?, Request::Type { text }),
        QaAction::Wait { ms } => client::request(&paths()?, Request::Wait { ms }),
        QaAction::Capture { label, delay_ms } => client::capture(&paths()?, &label, delay_ms),
        QaAction::RecordStart { label, output, fps } => client::record_start(&paths()?, &label, output, fps),
        QaAction::RecordStop => client::request(&paths()?, Request::RecordStop),
    }
}
