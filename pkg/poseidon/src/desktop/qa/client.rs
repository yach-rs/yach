//! `yach qa` commands: start/stop the session process and send it one request each.

use std::env::{current_dir, current_exe};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::ValueEnum;

use hades::utils::error::YachError;

use super::profiles::Profile;
use super::protocol::{Reply, Request};
use hades::utils::error::QaError;

/// Covers seeding, including the showcase profile's scripted agent turns.
const START_TIMEOUT: Duration = Duration::from_secs(600);
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);

/// Filesystem locations derived from one session directory name.
pub(super) struct SessionPaths {
    name: String,
    root: PathBuf,
    pub(super) config: PathBuf,
    pub(super) data: PathBuf,
    pub(super) socket: PathBuf,
    log: PathBuf,
}

impl SessionPaths {
    /// Resolves `.tmp/sessions/<name>` under the working directory and its `/tmp` socket.
    pub(super) fn new(name: &str, data_dir: Option<PathBuf>) -> Result<Self, YachError> {
        let mut components = Path::new(name).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(QaError::InvalidSession(name.to_owned()).into());
        }
        let root = current_dir()?.join(".tmp").join("sessions").join(name);
        let config = root.join("config");
        let digest = blake3::hash(config.as_os_str().as_encoded_bytes()).to_hex();
        Ok(Self {
            name: name.to_owned(),
            socket: PathBuf::from(format!("/tmp/yach-qa-{}.sock", &digest[..16])),
            log: root.join("yach-qa.log"),
            data: data_dir.unwrap_or_else(|| root.join("data")),
            config,
            root,
        })
    }

    /// The session directory name.
    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

/// Spawns the detached session process and waits until it has drawn its first frame.
pub(super) fn start(
    paths: &SessionPaths,
    width: u32,
    height: u32,
    profile: Option<Profile>,
    verbose: bool,
) -> Result<(), YachError> {
    if send(&paths.socket, &Request::Ping).is_ok() {
        return Err(QaError::AlreadyRunning(paths.socket.clone()).into());
    }
    match fs::remove_file(&paths.socket) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    fs::create_dir_all(&paths.root)?;
    let log = File::create(&paths.log)?;
    let mut command = Command::new(current_exe()?);
    command
        .args(["qa", "--session", &paths.name, "session"])
        .args(["--width", &width.to_string(), "--height", &height.to_string()])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0);
    if let Some(profile) = profile.as_ref().and_then(ValueEnum::to_possible_value) {
        command.args(["--profile", profile.get_name()]);
    }
    if verbose {
        command.arg("--verbose");
    }
    command.arg("--data-dir").arg(&paths.data);
    let mut child = command.spawn()?;

    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline {
        if child.try_wait()?.is_some() {
            return Err(QaError::StartFailed(paths.log.clone()).into());
        }
        if let Ok(Reply::Done) = send(&paths.socket, &Request::Ping) {
            println!(
                "QA session {} ready at {width}x{height}; log: {}",
                paths.name,
                paths.log.display()
            );
            return Ok(());
        }
        thread::sleep(POLL);
    }
    child.kill()?;
    child.wait()?;
    Err(QaError::StartFailed(paths.log.clone()).into())
}

/// Asks the session to stop and waits until its cleanup has removed the socket.
pub(super) fn stop(paths: &SessionPaths) -> Result<(), YachError> {
    request(paths, Request::Stop)?;
    let deadline = Instant::now() + STOP_TIMEOUT;
    while paths.socket.exists() {
        if Instant::now() >= deadline {
            return Err(QaError::StopTimeout.into());
        }
        thread::sleep(POLL);
    }
    println!("QA session {} stopped", paths.name);
    Ok(())
}

/// Saves a screenshot to `screenshots/qa_<label>_<unix-ms>.png` in the session directory.
pub(super) fn capture(paths: &SessionPaths, label: &str, delay_ms: u64) -> Result<(), YachError> {
    let directory = paths.root.join("screenshots");
    fs::create_dir_all(&directory)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = directory.join(format!("qa_{label}_{stamp}.png"));
    request(paths, Request::Capture { path, delay_ms })
}

/// Starts encoding video frames to `output` or `clips/qa_<label>_<unix-ms>.mp4`.
pub(super) fn record_start(
    paths: &SessionPaths,
    label: &str,
    output: Option<PathBuf>,
    fps: u32,
) -> Result<(), YachError> {
    let path = match output {
        Some(path) => {
            let absolute = if path.is_absolute() {
                path
            } else {
                current_dir()?.join(path)
            };
            if let Some(parent) = absolute.parent() {
                fs::create_dir_all(parent)?;
            }
            absolute
        }
        None => {
            let directory = paths.root.join("clips");
            fs::create_dir_all(&directory)?;
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            directory.join(format!("qa_{label}_{stamp}.mp4"))
        }
    };
    request(paths, Request::RecordStart { path, fps })
}

/// Sends one request and prints its outcome.
pub(super) fn request(paths: &SessionPaths, request: Request) -> Result<(), YachError> {
    match send(&paths.socket, &request)? {
        Reply::Done => Ok(()),
        Reply::Captured { path, width, height } => {
            println!("Captured {width}x{height}: {}", path.display());
            Ok(())
        }
        Reply::Recorded { path, frames } => {
            println!("Recorded {frames} frames: {}", path.display());
            Ok(())
        }
        Reply::Failed(message) => Err(QaError::Session(message).into()),
    }
}

fn send(socket: &Path, request: &Request) -> Result<Reply, YachError> {
    let mut stream = UnixStream::connect(socket).map_err(|_| QaError::NotRunning(socket.to_path_buf()))?;
    let mut line = serde_json::to_string(request).map_err(QaError::from)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(serde_json::from_str(&reply).map_err(QaError::from)?)
}
