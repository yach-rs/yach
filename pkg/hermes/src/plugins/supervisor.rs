//! Supervision of one explicitly enabled plugin executable.

use std::{io, path::Path, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdout, Command},
    runtime::Handle,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

use crate::labels;

use super::{
    projection::PluginError,
    wire::{self, HostMessage, MAX_LINE, PROTOCOL_VERSION, PluginMessage},
};

/// A plugin could not be started.
#[derive(Debug, thiserror::Error)]
#[error("{label}: {0}", label = labels::SPAWN_FAILED)]
pub(super) struct SpawnError(#[from] io::Error);

/// Events from a single plugin process, in protocol order.
#[derive(Debug)]
pub(super) enum PluginEvent {
    Message(PluginMessage),
    Incompatible { host: u32, plugin: u32 },
    Failed(String),
    Exited(Option<i32>),
}

/// Owns the writer and the lifecycle of one plugin child.
pub(super) struct PluginProcess {
    messages: mpsc::Sender<String>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl PluginProcess {
    pub(super) fn spawn(path: &Path, runtime: &Handle) -> Result<(Self, mpsc::Receiver<PluginEvent>), SpawnError> {
        let _guard = runtime.enter();
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other(labels::STDIN_UNAVAILABLE))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other(labels::STDOUT_UNAVAILABLE))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other(labels::STDERR_UNAVAILABLE))?;
        let (messages, mut outgoing) = mpsc::channel::<String>(64);
        let (events, receiver) = mpsc::channel(64);
        let (stop, mut stopped) = oneshot::channel();
        let task = runtime.spawn(async move {
            let stderr_task = tokio::spawn(async move {
                let mut buffer = [0; 4096];
                while let Ok(count) = stderr.read(&mut buffer).await {
                    if count == 0 { break; }
                    tracing::debug!(output = %String::from_utf8_lossy(&buffer[..count]), "Plugin stderr");
                }
            });
            let mut stdin = stdin;
            let initialize = HostMessage::Initialize { protocol: PROTOCOL_VERSION, host: "yach".to_owned() };
            let initial = wire::encode_line(&initialize).expect(labels::INITIALIZE_FITS);
            let (frames, mut incoming) = mpsc::channel(16);
            let reader_task = tokio::spawn(async move {
                let mut stdout = BufReader::new(stdout);
                loop {
                    let frame = read_frame(&mut stdout).await;
                    let done = !matches!(frame, Ok(Some(_)));
                    if frames.send(frame).await.is_err() || done { break; }
                }
            });
            let mut ready = false;
            let deadline = tokio::time::sleep(Duration::from_secs(10));
            tokio::pin!(deadline);
            let mut failure = None;
            let mut incompatible = None;
            let initial_write = tokio::select! {
                _ = &mut stopped => None,
                _ = &mut deadline => { failure = Some(labels::READY_TIMEOUT.to_owned()); None },
                result = stdin.write_all(initial.as_bytes()) => Some(result),
            };
            if let Some(Err(error)) = &initial_write {
                failure = Some(error.to_string());
            } else if initial_write.is_some() {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stopped => break,
                        _ = &mut deadline, if !ready => { failure = Some(labels::READY_TIMEOUT.to_owned()); break; },
                        line = incoming.recv() => match line {
                            Some(Ok(Some(line))) => match wire::decode_line::<PluginMessage>(&line) {
                                Ok(message) => {
                                    if !ready {
                                        match &message {
                                            PluginMessage::Ready { protocol, .. } if *protocol != PROTOCOL_VERSION => {
                                                incompatible = Some(*protocol);
                                                break;
                                            }
                                            PluginMessage::Ready { .. } => ready = true,
                                            _ => { failure = Some(labels::BEFORE_READY.to_owned()); break; }
                                        }
                                    } else if matches!(message, PluginMessage::Ready { .. }) {
                                        failure = Some(labels::DUPLICATE_READY.to_owned());
                                        break;
                                    }
                                    tokio::select! {
                                        _ = &mut stopped => break,
                                        sent = events.send(PluginEvent::Message(message)) => if sent.is_err() { break; },
                                    }
                                }
                                Err(error) => { failure = Some(error.to_string()); break; }
                            },
                            Some(Ok(None)) | None => break,
                            Some(Err(error)) => { failure = Some(error.to_string()); break; }
                        },
                        message = outgoing.recv() => match message {
                            Some(message) => {
                                tokio::select! {
                                    _ = &mut stopped => break,
                                    result = stdin.write_all(message.as_bytes()) => if let Err(error) = result {
                                        failure = Some(error.to_string()); break;
                                    },
                                }
                            },
                            None => break,
                        },
                    }
                }
            }
            // EOF may precede process exit; kill also covers explicit stop and protocol failure.
            let status = match child.try_wait() {
                Ok(Some(status)) => Some(status),
                _ => { let _ = child.start_kill(); child.wait().await.ok() }
            };
            reader_task.abort();
            stderr_task.abort();
            tokio::spawn(async move {
                if let Some(plugin) = incompatible {
                    let _ = events.send(PluginEvent::Incompatible { host: PROTOCOL_VERSION, plugin }).await;
                }
                if let Some(reason) = failure {
                    let _ = events.send(PluginEvent::Failed(reason)).await;
                }
                let _ = events.send(PluginEvent::Exited(status.and_then(|status| status.code()))).await;
            });
        });
        Ok((Self { messages, stop, task }, receiver))
    }

    pub(super) fn send(&self, message: HostMessage) -> Result<(), PluginError> {
        let line = wire::encode_line(&message).map_err(|error| PluginError::Failed(error.to_string()))?;
        self.messages
            .try_send(line)
            .map_err(|_| PluginError::Unavailable)
    }

    pub(super) async fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}

/// Read only up to the wire limit, requiring a newline even at EOF.
async fn read_frame(reader: &mut BufReader<ChildStdout>) -> io::Result<Option<String>> {
    let mut line = Vec::new();
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::other(labels::UNTERMINATED_FRAME))
            };
        }
        let end = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1);
        if line.len() + end > MAX_LINE {
            return Err(io::Error::other(labels::FRAME_EXCEEDS_LIMIT));
        }
        let complete = bytes[end - 1] == b'\n';
        line.extend_from_slice(&bytes[..end]);
        reader.consume(end);
        if complete {
            return String::from_utf8(line)
                .map(Some)
                .map_err(|_| io::Error::other(labels::FRAME_NOT_UTF8));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{PluginEvent, PluginProcess};
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    use tokio::runtime::Handle;

    async fn script(
        body: &str,
    ) -> (
        PluginProcess,
        tokio::sync::mpsc::Receiver<PluginEvent>,
        std::path::PathBuf,
    ) {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::write(&path, ["#!/bin/sh\n", body].concat()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        // Another test's fork can briefly inherit the script's write descriptor.
        let mut retries = 0;
        let (process, events) = loop {
            match PluginProcess::spawn(&path, &Handle::current()) {
                Ok(spawned) => break spawned,
                Err(error) if error.0.raw_os_error() == Some(26) && retries < 100 => {
                    retries += 1;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("failed to spawn test script: {error}"),
            }
        };
        (process, events, path)
    }

    #[tokio::test]
    async fn rejects_bad_frames_and_protocol_mismatch() {
        for (body, incompatible) in [
            ("printf '{'", false),
            ("printf '\\377\\n'", false),
            ("head -c 262145 /dev/zero | tr '\\0' x; printf '\\n'", false),
            (
                "printf '%s\\n' '{\"type\":\"ready\",\"protocol\":99,\"id\":\"p\",\"name\":\"P\",\"harnesses\":[]}'",
                true,
            ),
        ] {
            let (process, mut events, path) = script(body).await;
            let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(if incompatible {
                matches!(event, PluginEvent::Incompatible { .. })
            } else {
                matches!(event, PluginEvent::Failed(_))
            });
            process.stop().await;
            fs::remove_file(path).unwrap();
        }
    }

    #[tokio::test]
    async fn missing_ready_fails_by_deadline() {
        let (process, mut events, path) = script("exec sleep 30").await;
        let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, PluginEvent::Failed(_)));
        process.stop().await;
        fs::remove_file(path).unwrap();
    }
}
