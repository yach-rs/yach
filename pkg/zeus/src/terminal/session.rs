use std::borrow::Cow;
use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::Path;
use std::sync::Arc;

use aves::config::ConfigError;
use rio_vt::crosswords::Crosswords;
use rio_vt::event::WindowSize;
use rio_vt::event::sync::TerminalLock;
use thiserror::Error as ThisError;
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) use super::mechanism::{Listener, SessionEvent, SessionReply};
use super::mechanism::{MechanismError, TerminalMechanism};
use crate::labels::terminal as labels;

/// Desktop wrapper around a terminal mechanism.
pub(super) struct TerminalSession(TerminalMechanism);

impl TerminalSession {
    pub(super) fn spawn(
        program: &str,
        args: Vec<String>,
        directory: &Path,
    ) -> Result<(Self, UnboundedReceiver<SessionEvent>), TerminalError> {
        let size = WindowSize {
            cols: 80,
            rows: 24,
            width: 0,
            height: 0,
        };
        let (mechanism, events) =
            TerminalMechanism::spawn(program, args, directory, size).map_err(|error| match error {
                MechanismError::WorkingDirectoryNotUtf8 => TerminalError::WorkingDirectoryNotUtf8,
                MechanismError::Pty(error) => TerminalError::Pty(error),
                MechanismError::Machine(error) => TerminalError::Machine(error),
            })?;
        Ok((Self(mechanism), events))
    }

    pub(super) fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.0.write(bytes);
    }
    pub(super) fn resize(&self, size: WindowSize) {
        self.0.resize(size);
    }
    pub(super) fn grid(&self) -> &Arc<TerminalLock<Crosswords<Listener>>> {
        self.0.grid()
    }
    pub(super) fn clear_dirty(&self) {
        self.0.clear_dirty();
    }
}

/// Typed failures while constructing a desktop terminal session.
#[derive(Debug, ThisError)]
pub(super) enum TerminalError {
    #[error("{}", labels::settings_failed(&.0.to_string()))]
    Settings(#[source] ConfigError),
    #[error("{}", labels::HOME_UNAVAILABLE)]
    HomeUnavailable,
    #[error("{}", labels::WORKING_DIRECTORY_NOT_UTF8)]
    WorkingDirectoryNotUtf8,
    #[error("{}", labels::pty_failed(&.0.to_string()))]
    Pty(#[source] IoError),
    #[error("{}", labels::machine_failed(&.0.to_string()))]
    Machine(#[source] Box<dyn StdError>),
}
