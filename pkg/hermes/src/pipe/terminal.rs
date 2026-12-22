//! Host contract: `TerminalFactory::start`, `TerminalSession::{write, resize, screen,
//! subscribe, close}`, `TerminalEvent`, `TerminalOpenFailure`, and `ConnectionGuard::is_current`.
//! Registry rules: `may_control` and `plan_open`, returning `OpenPlan`.

use std::{io, path::Path};

use tokio::sync::broadcast;

use super::payloads::{TerminalAppRun, TerminalInputItem, TerminalSize, TerminalSnapshot};

pub use super::payloads::{
    MAX_TERMINAL_CELL_BYTES, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_INPUT_BYTES, MAX_TERMINAL_INPUT_ITEMS,
    MAX_TERMINAL_ROWS, MAX_TERMINAL_SNAPSHOT_BYTES,
};

/// Maximum live sessions held by one peer; opening beyond it is refused.
pub const MAX_TERMINAL_SESSIONS_PER_PEER: usize = 4;

/// Starts a shell in a host-resolved directory using settings read at each open.
pub trait TerminalFactory: Send + Sync {
    /// Starts a shell without executing a configured initial command.
    fn start(
        &self,
        working_directory: &Path,
        size: TerminalSize,
    ) -> Result<Box<dyn TerminalSession>, TerminalOpenFailure>;
}

/// A host shell handle. Input items are processed in their original order.
pub trait TerminalSession: Send {
    /// Writes text as typed and encodes named keys using the current cursor mode.
    fn write(&self, items: &[TerminalInputItem]) -> io::Result<()>;
    /// Resizes the grid and the underlying terminal.
    fn resize(&self, size: TerminalSize) -> io::Result<()>;
    /// Reads the current screen, independently of event delivery.
    fn screen(&self) -> TerminalSnapshot;
    /// Subscribes to output and exit notifications.
    fn subscribe(&self) -> broadcast::Receiver<TerminalEvent>;
    /// Ends the shell.
    fn close(&self);
}

/// A screen change or shell exit; the screen is read separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// Output changed the terminal.
    Output,
    /// The shell exited.
    Exited,
}

/// An open failure whose cause is logged by the host, not sent to the phone.
#[derive(Debug)]
pub struct TerminalOpenFailure;

/// A live transport-owned check of the current admitted pipe.
pub trait ConnectionGuard: Send + Sync {
    /// Checks at the time of the change; callers must not cache the answer.
    fn is_current(&self) -> bool;
}

/// Whether a caller's run owns a session.
pub(crate) fn may_control(caller: &TerminalAppRun, owner: &TerminalAppRun) -> bool {
    caller.same_run(owner)
}

/// Actions to perform in order: end old sessions, then reuse or start the requested session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OpenPlan {
    pub(crate) end: Vec<usize>,
    pub(crate) reuse: Option<usize>,
}

/// Plans an open over one peer's live sessions, marking those for the requested project.
/// Indices refer to the supplied slice; end all listed sessions before starting or reusing.
pub(crate) fn plan_open(caller: &TerminalAppRun, sessions: &[(&TerminalAppRun, bool)]) -> OpenPlan {
    let mut plan = OpenPlan {
        end: Vec::new(),
        reuse: None,
    };
    for (index, (owner, requested_project)) in sessions.iter().enumerate() {
        if !caller.same_run(owner) {
            plan.end.push(index);
        } else if *requested_project && plan.reuse.is_none() {
            plan.reuse = Some(index);
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::{OpenPlan, may_control, plan_open};
    use crate::pipe::payloads::TerminalAppRun;

    #[test]
    fn another_run_cannot_control_a_session() {
        let owner = TerminalAppRun("old".into());
        let caller = TerminalAppRun("new".into());
        assert!(!may_control(&caller, &owner));
        assert!(may_control(&owner, &owner));
    }

    #[test]
    fn new_run_ends_all_earlier_sessions_before_starting() {
        let old = TerminalAppRun("old".into());
        let caller = TerminalAppRun("new".into());
        assert_eq!(
            plan_open(&caller, &[(&old, true), (&old, false)]),
            OpenPlan {
                end: vec![0, 1],
                reuse: None
            }
        );
    }

    #[test]
    fn same_run_reuses_requested_project_session() {
        let caller = TerminalAppRun("current".into());
        assert_eq!(
            plan_open(&caller, &[(&caller, false), (&caller, true)]),
            OpenPlan {
                end: vec![],
                reuse: Some(1)
            }
        );
    }
}
