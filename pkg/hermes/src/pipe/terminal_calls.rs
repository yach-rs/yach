//! Host-side terminal calls and feed conversion. The transport supplies live authority.

use std::sync::Arc;

use aves::auth::MachineIssuerId;
use hades::project::{GetProjectInput, dispatch_get_project};
use tokio::sync::mpsc;

use super::host_calls::PipeHost;
use super::payloads::{TerminalAppRun, TerminalInputItem, TerminalRefusal, TerminalSessionId, TerminalSize};
use super::terminal::{ConnectionGuard, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_ROWS};
use super::terminal_registry::{TerminalFeed, TerminalRegistry};
use super::types::{CallSuccess, FeedError, FeedUpdate};

/// Resolves the project directory on the host before opening its shell.
pub(super) async fn open(
    host: &PipeHost,
    registry: &TerminalRegistry,
    peer: &MachineIssuerId,
    guard: Arc<dyn ConnectionGuard>,
    run: &TerminalAppRun,
    project_id: &str,
    size: TerminalSize,
) -> CallSuccess {
    if size.columns == 0 || size.rows == 0 || size.columns > MAX_TERMINAL_COLUMNS || size.rows > MAX_TERMINAL_ROWS {
        return CallSuccess::TerminalRefused {
            refusal: TerminalRefusal::GridOutOfBounds {
                max_columns: MAX_TERMINAL_COLUMNS,
                max_rows: MAX_TERMINAL_ROWS,
            },
        };
    }
    let root = dispatch_get_project(
        &host.requests,
        GetProjectInput {
            project_id: project_id.to_owned(),
        },
    )
    .await
    .ok()
    .and_then(|output| {
        output
            .project
            .local_binding
            .and_then(|binding| binding.root)
    });
    let Some(root) = root else {
        return CallSuccess::TerminalRefused {
            refusal: TerminalRefusal::Unavailable,
        };
    };
    let registry = registry.clone();
    let peer = peer.clone();
    let run = run.clone();
    let project_id = project_id.to_owned();
    let result =
        tokio::task::spawn_blocking(move || registry.open(&peer, &run, &project_id, &root, size, guard.as_ref()))
            .await
            .unwrap_or(Err(TerminalRefusal::Unavailable));
    match result {
        Ok(session) => CallSuccess::TerminalOpened {
            session,
            size,
            max_columns: MAX_TERMINAL_COLUMNS,
            max_rows: MAX_TERMINAL_ROWS,
        },
        Err(refusal) => CallSuccess::TerminalRefused { refusal },
    }
}

fn accepted(result: Result<(), TerminalRefusal>) -> CallSuccess {
    match result {
        Ok(()) => CallSuccess::TerminalAccepted,
        Err(refusal) => CallSuccess::TerminalRefused { refusal },
    }
}

/// Writes the input in the order supplied, without replay.
pub(super) fn input(
    registry: &TerminalRegistry,
    peer: &MachineIssuerId,
    guard: &dyn ConnectionGuard,
    run: &TerminalAppRun,
    session: &TerminalSessionId,
    items: &[TerminalInputItem],
) -> CallSuccess {
    accepted(registry.input(peer, run, session, items, guard))
}

/// Resizes an owned session.
pub(super) fn resize(
    registry: &TerminalRegistry,
    peer: &MachineIssuerId,
    guard: &dyn ConnectionGuard,
    run: &TerminalAppRun,
    session: &TerminalSessionId,
    size: TerminalSize,
) -> CallSuccess {
    accepted(registry.resize(peer, run, session, size, guard))
}

/// Closes this peer's sessions for the named app run.
pub(super) fn close(
    registry: &TerminalRegistry,
    peer: &MachineIssuerId,
    guard: &dyn ConnectionGuard,
    run: &TerminalAppRun,
) -> CallSuccess {
    accepted(registry.close_run(peer, run, guard))
}

/// Commits an owned feed under the supplied live connection authority.
pub(super) fn subscribe(
    registry: &TerminalRegistry,
    peer: &MachineIssuerId,
    guard: &dyn ConnectionGuard,
    run: &TerminalAppRun,
    session: &TerminalSessionId,
) -> Result<mpsc::Receiver<FeedUpdate>, FeedError> {
    let mut source = registry
        .subscribe(peer, run, session, guard)
        .map_err(|refusal| match refusal {
            TerminalRefusal::NotOwned => FeedError::NotAuthorized,
            TerminalRefusal::Ended => FeedError::Invalid,
            _ => FeedError::Unavailable,
        })?;
    let session = session.clone();
    let (sender, receiver) = mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            let update = tokio::select! {
                _ = sender.closed() => return,
                update = source.recv() => match update {
                    Some(TerminalFeed::Screen(snapshot)) => FeedUpdate::TerminalScreen { session: session.clone(), snapshot },
                    Some(TerminalFeed::Oversize) => FeedUpdate::TerminalOversize { session: session.clone() },
                    Some(TerminalFeed::Ended) => {
                        let _ = sender.send(FeedUpdate::TerminalEnded { session }).await;
                        return;
                    }
                    None => return,
                },
            };
            if sender.send(update).await.is_err() {
                return;
            }
        }
    });
    Ok(receiver)
}
