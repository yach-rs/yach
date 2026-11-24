use std::fs::{File, OpenOptions, Permissions, TryLockError, remove_file, set_permissions};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use super::{DesktopAction, LaunchKind, instance_name};
use hades::utils::error::YachError;

pub(crate) struct Instance {
    socket: PathBuf,
    listener: JoinHandle<()>,
    _lock: File,
}

impl Instance {
    pub(crate) async fn claim(
        data_dir: &Path,
        kind: LaunchKind,
        actions: mpsc::Sender<DesktopAction>,
    ) -> Result<Option<Self>, YachError> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(data_dir.join("instance.lock"))?;
        #[expect(
            clippy::disallowed_macros,
            reason = "Socket filenames are stable machine identifiers"
        )]
        let socket = PathBuf::from("/tmp").join(format!("{}.sock", instance_name(data_dir)));
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                if kind == LaunchKind::Command {
                    return Err(YachError::AlreadyRunning);
                }
                if kind == LaunchKind::Window {
                    activate(&socket).await?;
                }
                return Ok(None);
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        match remove_file(&socket) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let listener = UnixListener::bind(&socket)?;
        set_permissions(&socket, Permissions::from_mode(0o600))?;
        let listener = tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(connection) => connection,
                    Err(error) => {
                        tracing::error!(%error, "Instance listener failed");
                        break;
                    }
                };
                let result = timeout(Duration::from_secs(3), async {
                    let request = stream.read_u8().await?;
                    let accepted =
                        request == 1 && kind != LaunchKind::Command && actions.try_send(DesktopAction::Open).is_ok();
                    stream.write_u8(u8::from(accepted)).await
                })
                .await;
                if !matches!(result, Ok(Ok(()))) {
                    tracing::warn!("Instance activation exchange failed");
                }
            }
        });
        Ok(Some(Self {
            socket,
            listener,
            _lock: lock,
        }))
    }

    pub(crate) async fn close(self) -> Result<(), YachError> {
        Ok(())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.listener.abort();
        if let Err(error) = remove_file(&self.socket) {
            tracing::warn!(%error, "Could not remove instance socket");
        }
    }
}

async fn activate(socket: &Path) -> Result<(), YachError> {
    let result = timeout(Duration::from_secs(3), async {
        let mut stream = loop {
            match UnixStream::connect(socket).await {
                Ok(stream) => break stream,
                Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                    sleep(Duration::from_millis(25)).await;
                }
                Err(error) => return Err(YachError::Io(error)),
            }
        };
        stream.write_u8(1).await?;
        if stream.read_u8().await? == 1 {
            Ok(())
        } else {
            Err(YachError::AlreadyRunning)
        }
    })
    .await?;
    result
}
