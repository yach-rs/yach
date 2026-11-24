use std::future::Future;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
#[cfg(windows)]
use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_logoff, ctrl_shutdown};

use super::application::YachApplication;
use hades::utils::error::YachError;

/// Runs an operation in the executor context and shuts down before returning or resuming a panic.
pub(crate) fn with_shutdown(
    runtime: YachApplication,
    operation: impl FnOnce(&YachApplication) -> Result<(), YachError>,
) -> Result<(), YachError> {
    let shutdown_requested = *runtime.shutdown_signal().borrow();
    let result = catch_unwind(AssertUnwindSafe(|| {
        if shutdown_requested {
            Ok(())
        } else {
            let _runtime_guard = runtime.executor.enter();
            operation(&runtime)
        }
    }));
    let shutdown = runtime.shutdown();
    match result {
        Ok(result) => result.and(shutdown),
        Err(panic) => {
            if let Err(error) = shutdown {
                tracing::error!(%error, "Runtime shutdown failed after a panic");
            }
            resume_unwind(panic)
        }
    }
}

pub(crate) struct Shutdown {
    requested: watch::Receiver<bool>,
    trap: JoinHandle<()>,
}

impl Shutdown {
    pub(crate) fn new(executor: &Runtime) -> io::Result<Self> {
        let _guard = executor.enter();
        let trap = signal_trap()?;
        let (sender, requested) = watch::channel(false);
        let trap = executor.spawn(async move {
            let signal = trap.await;
            tracing::info!(signal, "Shutdown requested");
            sender.send_replace(true);
        });
        Ok(Self { requested, trap })
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<bool> {
        self.requested.clone()
    }

    pub(crate) async fn run_until_requested<F>(&self, operation: F) -> Result<(), YachError>
    where
        F: Future<Output = Result<(), YachError>>,
    {
        until_requested(self.subscribe(), operation).await
    }
}

/// Runs `operation` until it finishes or `requested` turns true; a request returns `Ok` and drops the operation.
pub(crate) async fn until_requested<F>(mut requested: watch::Receiver<bool>, operation: F) -> Result<(), YachError>
where
    F: Future<Output = Result<(), YachError>>,
{
    tokio::select! {
        biased;
        _ = requested.wait_for(|requested| *requested) => Ok(()),
        result = operation => result,
    }
}

impl Drop for Shutdown {
    fn drop(&mut self) {
        self.trap.abort();
    }
}

#[cfg(unix)]
fn signal_trap() -> io::Result<impl Future<Output = &'static str>> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut quit = signal(SignalKind::quit())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => "SIGINT",
            _ = terminate.recv() => "SIGTERM",
            _ = hangup.recv() => "SIGHUP",
            _ = quit.recv() => "SIGQUIT",
        }
    })
}

#[cfg(windows)]
fn signal_trap() -> io::Result<impl Future<Output = &'static str>> {
    let mut interrupt = ctrl_c()?;
    let mut break_signal = ctrl_break()?;
    let mut close = ctrl_close()?;
    let mut logoff = ctrl_logoff()?;
    let mut shutdown = ctrl_shutdown()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => "CTRL_C",
            _ = break_signal.recv() => "CTRL_BREAK",
            _ = close.recv() => "CTRL_CLOSE",
            _ = logoff.recv() => "CTRL_LOGOFF",
            _ = shutdown.recv() => "CTRL_SHUTDOWN",
        }
    })
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::io::{Error, ErrorKind};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;

    #[cfg(unix)]
    use std::env::{current_exe, var_os};
    #[cfg(unix)]
    use std::io::{BufRead, BufReader, Write, stdout};
    #[cfg(unix)]
    use std::process::{Command, Stdio};

    #[cfg(unix)]
    use tokio::runtime::Builder;
    use tokio::sync::{oneshot, watch};
    use tokio::time::timeout;

    use super::{Shutdown, YachError};

    #[tokio::test]
    async fn shutdown_cancels_an_in_progress_operation() {
        let (sender, requested) = watch::channel(false);
        let (started_tx, started_rx) = oneshot::channel();
        let trap = tokio::spawn(async move {
            started_rx.await.unwrap();
            sender.send_replace(true);
        });
        let shutdown = Shutdown { requested, trap };

        let result = timeout(
            Duration::from_secs(5),
            shutdown.run_until_requested(async {
                started_tx.send(()).unwrap();
                pending().await
            }),
        )
        .await
        .unwrap();

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn shutdown_drops_the_pending_operation_before_returning() {
        struct DropProbe(Arc<AtomicBool>);
        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let (sender, requested) = watch::channel(false);
        let (started_tx, started_rx) = oneshot::channel();
        let trap = tokio::spawn(async move {
            started_rx.await.unwrap();
            sender.send_replace(true);
        });
        let shutdown = Shutdown { requested, trap };
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = DropProbe(Arc::clone(&dropped));
        shutdown
            .run_until_requested(async move {
                let _probe = probe;
                started_tx.send(()).unwrap();
                pending().await
            })
            .await
            .unwrap();
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn shutdown_is_retained_for_late_subscribers() {
        let (_sender, requested) = watch::channel(true);
        let trap = tokio::spawn(pending());
        let shutdown = Shutdown { requested, trap };

        for _ in 0..2 {
            let result = timeout(Duration::from_secs(5), shutdown.run_until_requested(pending()))
                .await
                .unwrap();
            assert!(result.is_ok());
        }
    }

    #[tokio::test]
    async fn completed_operation_preserves_its_typed_failure() {
        let (_sender, requested) = watch::channel(false);
        let trap = tokio::spawn(pending());
        let shutdown = Shutdown { requested, trap };

        let result = shutdown
            .run_until_requested(async { Err(Error::from(ErrorKind::PermissionDenied).into()) })
            .await;

        assert!(matches!(result, Err(YachError::Io(error)) if error.kind() == ErrorKind::PermissionDenied));
    }

    #[cfg(unix)]
    #[test]
    fn unix_shutdown_signals_are_trapped_in_isolated_processes() {
        const CHILD_ENV: &str = "YACH_SHUTDOWN_SIGNAL_TEST_CHILD";
        const READY: &str = "YACH_SHUTDOWN_TRAP_READY";
        if var_os(CHILD_ENV).is_some() {
            let executor = Builder::new_multi_thread().enable_all().build().unwrap();
            let shutdown = Shutdown::new(&executor).unwrap();
            let mut requested = shutdown.subscribe();
            println!("{READY}");
            stdout().flush().unwrap();
            executor.block_on(async {
                timeout(Duration::from_secs(10), requested.wait_for(|requested| *requested))
                    .await
                    .unwrap()
                    .unwrap();
            });
            return;
        }

        for signal in ["INT", "TERM", "HUP", "QUIT"] {
            let mut child = Command::new(current_exe().unwrap())
                .args([
                    "--exact",
                    "desktop::shutdown::tests::unix_shutdown_signals_are_trapped_in_isolated_processes",
                    "--nocapture",
                ])
                .env(CHILD_ENV, "1")
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            loop {
                let mut line = String::new();
                assert!(
                    output.read_line(&mut line).unwrap() > 0,
                    "child exited before signal registration"
                );
                if line.contains(READY) {
                    break;
                }
            }
            let delivered = Command::new("kill")
                .args(["-s", signal, &child.id().to_string()])
                .status()
                .unwrap();
            assert!(delivered.success(), "could not send SIG{signal}");
            assert!(
                child.wait().unwrap().success(),
                "SIG{signal} did not shut down gracefully"
            );
        }
    }
}
