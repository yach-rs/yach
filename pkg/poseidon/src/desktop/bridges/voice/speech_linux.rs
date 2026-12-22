//! Local-only Speech Dispatcher client.

use std::collections::VecDeque;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use zeus::{SpeechEnd, VoiceDone, VoiceSpeech, VoiceToken};

enum Control {
    Speak(VoiceToken, Vec<String>, VoiceDone<SpeechEnd>),
    Stop,
}

struct Utterances {
    token: VoiceToken,
    remaining: VecDeque<String>,
    done: VoiceDone<SpeechEnd>,
}

/// A client restricted to the user's local Speech Dispatcher socket.
pub(super) struct SpeechDispatcher {
    sender: mpsc::Sender<Control>,
    available: Arc<AtomicBool>,
}

impl SpeechDispatcher {
    pub(super) fn new() -> Option<Self> {
        let runtime = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
        let address = env::var_os("SPEECHD_ADDRESS");
        let path = local_socket(&runtime, address.as_deref())?;
        let runtime_meta = fs::symlink_metadata(&runtime).ok()?;
        let dispatcher_meta = fs::symlink_metadata(runtime.join("speech-dispatcher")).ok()?;
        let socket_meta = fs::symlink_metadata(&path).ok()?;
        let uid = fs::metadata("/proc/self").ok()?.uid();
        if !runtime_meta.is_dir()
            || runtime_meta.uid() != uid
            || !dispatcher_meta.is_dir()
            || dispatcher_meta.uid() != uid
            || !socket_meta.file_type().is_socket()
            || socket_meta.uid() != uid
        {
            return None;
        }
        Some(Self::start(path))
    }

    fn start(path: PathBuf) -> Self {
        Self::start_with_deadlines(path, Deadlines::default())
    }

    fn start_with_deadlines(path: PathBuf, deadlines: Deadlines) -> Self {
        let (sender, receiver) = mpsc::channel();
        let available = Arc::new(AtomicBool::new(true));
        let alive = available.clone();
        thread::spawn(move || worker(path, receiver, alive, deadlines));
        Self { sender, available }
    }
}

#[derive(Clone, Copy)]
struct Deadlines {
    reply: Duration,
    playback_base: Duration,
    playback_per_char: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            reply: Duration::from_secs(2),
            playback_base: Duration::from_secs(60),
            playback_per_char: Duration::from_secs(1),
        }
    }
}

impl VoiceSpeech for SpeechDispatcher {
    fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn speak(&self, token: VoiceToken, utterances: Vec<String>, done: VoiceDone<SpeechEnd>) {
        if let Err(error) = self.sender.send(Control::Speak(token, utterances, done))
            && let Control::Speak(token, _, done) = error.0
        {
            done(token, SpeechEnd::Failed);
        }
    }

    fn stop(&self) {
        let _ = self.sender.send(Control::Stop);
    }
}

fn local_socket(runtime: &Path, address: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = runtime.join("speech-dispatcher/speechd.sock");
    if !runtime.is_absolute() {
        return None;
    }
    if let Some(address) = address {
        let mut allowed = std::ffi::OsString::from("unix_socket:");
        allowed.push(path.as_os_str());
        if address != allowed.as_os_str() {
            return None;
        }
    }
    Some(path)
}

struct Connection {
    stream: UnixStream,
    bytes: Vec<u8>,
    lines: Vec<String>,
    code: Option<u16>,
}

impl Connection {
    fn connect(path: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(Duration::from_millis(40)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        Ok(Self {
            stream,
            bytes: Vec::new(),
            lines: Vec::new(),
            code: None,
        })
    }

    fn send(&mut self, command: &str) -> io::Result<()> {
        self.stream.write_all(command.as_bytes())
    }

    /// Reads one complete reply or event, retaining partial reads across timeouts.
    fn receive(&mut self) -> io::Result<Option<(u16, Vec<String>)>> {
        loop {
            if let Some(end) = self.bytes.windows(2).position(|bytes| bytes == b"\r\n") {
                let line: Vec<_> = self.bytes.drain(..end + 2).collect();
                let line = std::str::from_utf8(&line[..end]).map_err(|_| io::ErrorKind::InvalidData)?;
                let raw = line.as_bytes();
                if raw.len() < 4 || !raw[..3].iter().all(u8::is_ascii_digit) || !matches!(raw[3], b'-' | b' ') {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let code: u16 = line[..3].parse().map_err(|_| io::ErrorKind::InvalidData)?;
                if self.code.is_some_and(|previous| previous != code) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.code = Some(code);
                self.lines.push(line[4..].to_owned());
                if raw[3] == b' ' {
                    self.code = None;
                    return Ok(Some((code, std::mem::take(&mut self.lines))));
                }
                continue;
            }
            let mut buffer = [0; 4096];
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(size) => self.bytes.extend_from_slice(&buffer[..size]),
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn text_block(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut block = String::new();
    for line in normalized.split('\n') {
        if line.starts_with('.') {
            block.push('.');
        }
        block.push_str(line);
        block.push_str("\r\n");
    }
    block.push_str(".\r\n");
    block
}

enum Pending {
    Identify,
    Notify,
    Speak(String),
    Data,
    Cancel,
}

fn finish(current: &mut Option<Utterances>, end: SpeechEnd) {
    if let Some(current) = current.take() {
        (current.done)(current.token, end);
    }
}

fn apply_control(
    control: Control,
    current: &mut Option<Utterances>,
    pending: &Option<Pending>,
    message_id: &Option<String>,
    cancel: &mut bool,
) {
    if current.is_some() || message_id.is_some() || matches!(pending, Some(Pending::Speak(_) | Pending::Data)) {
        *cancel = true;
    }
    finish(current, SpeechEnd::Stopped);
    if let Control::Speak(token, utterances, done) = control {
        *current = Some(Utterances {
            token,
            remaining: utterances.into(),
            done,
        });
    }
}

fn identify(path: &Path) -> io::Result<Connection> {
    let mut connected = Connection::connect(path)?;
    let user = env::var("USER").unwrap_or_else(|_| "user".to_owned());
    let user: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let mut command = String::from("SET self CLIENT_NAME ");
    command.push_str(&user);
    command.push_str(":yach:main\r\n");
    connected.send(&command)?;
    Ok(connected)
}

fn handle_reply(
    conn: &mut Connection,
    pending: &mut Option<Pending>,
    ready: &mut bool,
    message_id: &mut Option<String>,
    code: u16,
    lines: &[String],
) -> io::Result<()> {
    let Some(command) = pending.take() else { return Ok(()) };
    if !(200..300).contains(&code) {
        return Err(io::ErrorKind::Other.into());
    }
    match command {
        Pending::Identify => {
            *pending = Some(Pending::Notify);
            conn.send("SET self NOTIFICATION all on\r\n")
        }
        Pending::Notify => {
            *ready = true;
            Ok(())
        }
        Pending::Speak(text) if code == 230 => {
            *pending = Some(Pending::Data);
            conn.send(&text_block(&text))
        }
        Pending::Speak(_) => Err(io::ErrorKind::InvalidData.into()),
        Pending::Data if code == 225 && lines.len() >= 2 => {
            *message_id = Some(lines[0].clone());
            Ok(())
        }
        Pending::Data => Err(io::ErrorKind::InvalidData.into()),
        Pending::Cancel => Ok(()),
    }
}

fn next_command(
    cancel: &mut bool,
    message_id: &mut Option<String>,
    current: &mut Option<Utterances>,
) -> Option<(String, Pending)> {
    if *cancel {
        *cancel = false;
        *message_id = None;
        Some(("CANCEL self\r\n".to_owned(), Pending::Cancel))
    } else if message_id.is_none() {
        match current
            .as_mut()
            .and_then(|entry| entry.remaining.pop_front())
        {
            Some(text) => Some(("SPEAK\r\n".to_owned(), Pending::Speak(text))),
            None => {
                finish(current, SpeechEnd::Finished);
                None
            }
        }
    } else {
        None
    }
}

fn worker(path: PathBuf, receiver: mpsc::Receiver<Control>, available: Arc<AtomicBool>, deadlines: Deadlines) {
    let mut connection: Option<Connection> = None;
    let mut current: Option<Utterances> = None;
    let mut pending: Option<Pending> = None;
    let mut message_id: Option<String> = None;
    let mut cancel = false;
    let mut ready = false;
    let mut deadline: Option<Instant> = None;
    let mut playback = deadlines.playback_base;
    loop {
        let first = if connection.is_none() && current.is_none() {
            match receiver.recv() {
                Ok(control) => Some(control),
                Err(_) => break,
            }
        } else {
            receiver.try_recv().ok()
        };
        for control in first.into_iter().chain(receiver.try_iter()) {
            // A submitted message can keep playing after disconnect, so wait for
            // its reply and cancel it on the same connection.
            if pending.is_some() && !matches!(pending, Some(Pending::Data)) && connection.is_some() {
                connection = None;
                pending = None;
                message_id = None;
                ready = false;
                cancel = false;
                deadline = None;
            }
            apply_control(control, &mut current, &pending, &message_id, &mut cancel);
            if connection.is_none() {
                cancel = false;
            }
        }
        if connection.is_none() && current.is_some() {
            match identify(&path) {
                Ok(connected) => {
                    connection = Some(connected);
                    pending = Some(Pending::Identify);
                    deadline = Some(Instant::now() + deadlines.reply);
                }
                Err(_) => finish(&mut current, SpeechEnd::Failed),
            }
            continue;
        }
        let Some(conn) = connection.as_mut() else { continue };
        if deadline.is_some_and(|end| Instant::now() >= end) {
            finish(&mut current, SpeechEnd::Failed);
            connection = None;
            ready = false;
            pending = None;
            message_id = None;
            cancel = false;
            deadline = None;
            continue;
        }
        if pending.is_none()
            && ready
            && let Some((command, next)) = next_command(&mut cancel, &mut message_id, &mut current)
        {
            if conn.send(&command).is_err() {
                finish(&mut current, SpeechEnd::Failed);
                let _ = conn.send("QUIT\r\n");
                connection = None;
                ready = false;
                pending = None;
                message_id = None;
                cancel = false;
                continue;
            }
            if let Pending::Speak(text) = &next {
                let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
                playback = deadlines
                    .playback_base
                    .saturating_add(deadlines.playback_per_char.saturating_mul(chars));
            }
            pending = Some(next);
            deadline = Some(Instant::now() + deadlines.reply);
        }
        if current.is_none() && message_id.is_none() && pending.is_none() && !cancel {
            let _ = conn.send("QUIT\r\n");
            connection = None;
            ready = false;
            continue;
        }
        match conn.receive() {
            Ok(Some((code, lines))) if (700..800).contains(&code) => {
                if lines.first() == message_id.as_ref() && matches!(code, 702 | 703) {
                    message_id = None;
                    if pending.is_none() {
                        deadline = None;
                    }
                    if code == 703 && !cancel {
                        finish(&mut current, SpeechEnd::Stopped);
                    }
                }
            }
            Ok(Some((code, lines))) => {
                if pending.is_none() {
                    continue;
                }
                if handle_reply(conn, &mut pending, &mut ready, &mut message_id, code, &lines).is_err() {
                    finish(&mut current, SpeechEnd::Failed);
                    let _ = conn.send("QUIT\r\n");
                    connection = None;
                    ready = false;
                    pending = None;
                    message_id = None;
                    cancel = false;
                    deadline = None;
                } else if pending.is_some() {
                    deadline = Some(Instant::now() + deadlines.reply);
                } else if message_id.is_some() {
                    deadline = Instant::now().checked_add(playback);
                } else {
                    deadline = None;
                }
            }
            Ok(None) => {}
            Err(_) => {
                finish(&mut current, SpeechEnd::Failed);
                let _ = conn.send("QUIT\r\n");
                connection = None;
                ready = false;
                pending = None;
                message_id = None;
                cancel = false;
                deadline = None;
            }
        }
        if Arc::strong_count(&available) == 1 {
            if let Some(conn) = connection.as_mut() {
                let _ = conn.send("QUIT\r\n");
            }
            break;
        }
    }
    finish(&mut current, SpeechEnd::Stopped);
    available.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    fn read_line(reader: &mut BufReader<UnixStream>) -> String {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line
    }

    fn reply(reader: &mut BufReader<UnixStream>, text: &str) {
        reader.get_mut().write_all(text.as_bytes()).unwrap();
    }

    fn handshake(reader: &mut BufReader<UnixStream>) {
        let identity = read_line(reader);
        assert!(identity.starts_with("SET self CLIENT_NAME "));
        assert!(identity.ends_with(":yach:main\r\n"));
        reply(reader, "208 OK\r\n");
        assert_eq!(read_line(reader), "SET self NOTIFICATION all on\r\n");
        reply(reader, "200 OK\r\n");
    }

    fn short_deadlines() -> Deadlines {
        Deadlines {
            reply: Duration::from_millis(150),
            playback_base: Duration::from_millis(150),
            playback_per_char: Duration::ZERO,
        }
    }

    fn healthy_speech(listener: &UnixListener) {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        handshake(&mut reader);
        assert_eq!(read_line(&mut reader), "SPEAK\r\n");
        reply(&mut reader, "230 OK\r\n");
        assert_eq!(read_line(&mut reader), "fresh\r\n");
        assert_eq!(read_line(&mut reader), ".\r\n");
        reply(&mut reader, "225-3\r\n225 OK\r\n702-3\r\n702-2\r\n702 END\r\n");
    }

    fn speak_to(client: &SpeechDispatcher, token: u64, text: &str, tx: mpsc::Sender<(VoiceToken, SpeechEnd)>) {
        client.speak(
            VoiceToken(token),
            vec![text.into()],
            Box::new(move |token, end| {
                tx.send((token, end)).unwrap();
            }),
        );
    }

    #[test]
    fn stalled_reply_expires_once_and_next_speech_reconnects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            assert!(read_line(&mut reader).starts_with("SET self CLIENT_NAME "));
            assert_eq!(read_line(&mut reader), "");
            healthy_speech(&listener);
        });
        let client = SpeechDispatcher::start_with_deadlines(path, short_deadlines());
        let (tx, rx) = mpsc::channel();
        speak_to(&client, 1, "stalled", tx.clone());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (VoiceToken(1), SpeechEnd::Failed)
        );
        speak_to(&client, 2, "fresh", tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (VoiceToken(2), SpeechEnd::Finished)
        );
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        server.join().unwrap();
    }

    #[test]
    fn missing_completion_event_expires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            handshake(&mut reader);
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK\r\n");
            assert_eq!(read_line(&mut reader), "stalled\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            reply(&mut reader, "225-9\r\n225 OK\r\n");
            assert_eq!(read_line(&mut reader), "");
        });
        let client = SpeechDispatcher::start_with_deadlines(path, short_deadlines());
        let (tx, rx) = mpsc::channel();
        speak_to(&client, 1, "stalled", tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (VoiceToken(1), SpeechEnd::Failed)
        );
        server.join().unwrap();
    }

    #[test]
    fn stop_abandons_stalled_command_and_next_speech_reconnects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (seen, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            assert!(read_line(&mut reader).starts_with("SET self CLIENT_NAME "));
            seen.send(()).unwrap();
            assert_eq!(read_line(&mut reader), "");
            healthy_speech(&listener);
        });
        let client = SpeechDispatcher::start_with_deadlines(
            path,
            Deadlines {
                reply: Duration::from_secs(5),
                ..short_deadlines()
            },
        );
        let (tx, rx) = mpsc::channel();
        speak_to(&client, 1, "stalled", tx.clone());
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        client.stop();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (VoiceToken(1), SpeechEnd::Stopped)
        );
        speak_to(&client, 2, "fresh", tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (VoiceToken(2), SpeechEnd::Finished)
        );
        server.join().unwrap();
    }

    #[test]
    fn address_policy_accepts_only_the_default_local_socket() {
        let root = Path::new("/run/user/42");
        assert_eq!(
            local_socket(root, None),
            Some(root.join("speech-dispatcher/speechd.sock"))
        );
        assert!(
            local_socket(
                root,
                Some("unix_socket:/run/user/42/speech-dispatcher/speechd.sock".as_ref())
            )
            .is_some()
        );
        assert!(local_socket(root, Some("unix_socket:/tmp/other".as_ref())).is_none());
        assert!(local_socket(root, Some("inet_socket:localhost:6560".as_ref())).is_none());
        assert!(local_socket(Path::new("relative"), None).is_none());
    }

    #[test]
    fn handshake_framing_and_end_event_complete_the_issued_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            handshake(&mut reader);
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK RECEIVING DATA\r\n");
            assert_eq!(read_line(&mut reader), "hello\r\n");
            assert_eq!(read_line(&mut reader), "..dot\r\n");
            assert_eq!(read_line(&mut reader), "...two\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            reply(
                &mut reader,
                "225-17\r\n225 OK MESSAGE QUEUED\r\n701-17\r\n701-5\r\n701 BEGIN\r\n702-17\r\n702-5\r\n702 END\r\n",
            );
            assert_eq!(read_line(&mut reader), "QUIT\r\n");
        });
        let client = SpeechDispatcher::start(path);
        let (tx, rx) = mpsc::channel();
        client.speak(
            VoiceToken(7),
            vec!["hello\n.dot\n..two".into()],
            Box::new(move |token, end| {
                tx.send((token, end)).unwrap();
            }),
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            (VoiceToken(7), SpeechEnd::Finished)
        );
        server.join().unwrap();
    }

    #[test]
    fn stop_cancels_while_data_reply_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (queued, wait) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            handshake(&mut reader);
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK\r\n");
            assert_eq!(read_line(&mut reader), "first\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            queued.send(()).unwrap();
            resume.recv().unwrap();
            reply(&mut reader, "225-9\r\n225 OK\r\n");
            assert_eq!(read_line(&mut reader), "CANCEL self\r\n");
            reply(&mut reader, "200 OK\r\n");
            assert_eq!(read_line(&mut reader), "QUIT\r\n");
        });
        let client = SpeechDispatcher::start(path);
        let (tx, rx) = mpsc::channel();
        client.speak(
            VoiceToken(2),
            vec!["first".into(), "second".into()],
            Box::new(move |token, end| {
                tx.send((token, end)).unwrap();
            }),
        );
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        client.stop();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            (VoiceToken(2), SpeechEnd::Stopped)
        );
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn stop_cancels_current_and_remaining_utterances() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (queued, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            handshake(&mut reader);
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK\r\n");
            assert_eq!(read_line(&mut reader), "first\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            reply(&mut reader, "225-9\r\n225 OK\r\n");
            queued.send(()).unwrap();
            assert_eq!(read_line(&mut reader), "CANCEL self\r\n");
            reply(&mut reader, "200 OK\r\n");
        });
        let client = SpeechDispatcher::start(path);
        let (tx, rx) = mpsc::channel();
        client.speak(
            VoiceToken(2),
            vec!["first".into(), "second".into()],
            Box::new(move |token, end| {
                tx.send((token, end)).unwrap();
            }),
        );
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        client.stop();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            (VoiceToken(2), SpeechEnd::Stopped)
        );
        server.join().unwrap();
    }

    #[test]
    fn new_speech_cancels_the_old_before_sending_the_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (queued, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            handshake(&mut reader);
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK\r\n");
            assert_eq!(read_line(&mut reader), "old\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            reply(&mut reader, "225-1\r\n225 OK\r\n");
            queued.send(()).unwrap();
            assert_eq!(read_line(&mut reader), "CANCEL self\r\n");
            reply(&mut reader, "703-1\r\n703-2\r\n703 CANCELLED\r\n200 OK\r\n");
            assert_eq!(read_line(&mut reader), "SPEAK\r\n");
            reply(&mut reader, "230 OK\r\n");
            assert_eq!(read_line(&mut reader), "new\r\n");
            assert_eq!(read_line(&mut reader), ".\r\n");
            reply(
                &mut reader,
                "225-3\r\n225 OK\r\n702-1\r\n702-2\r\n702 END\r\n702-3\r\n702-2\r\n702 END\r\n",
            );
        });
        let client = SpeechDispatcher::start(path);
        let (tx, rx) = mpsc::channel();
        let old = tx.clone();
        client.speak(
            VoiceToken(1),
            vec!["old".into(), "never".into()],
            Box::new(move |token, end| {
                old.send((token, end)).unwrap();
            }),
        );
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        client.speak(
            VoiceToken(2),
            vec!["new".into()],
            Box::new(move |token, end| {
                tx.send((token, end)).unwrap();
            }),
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            (VoiceToken(1), SpeechEnd::Stopped)
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            (VoiceToken(2), SpeechEnd::Finished)
        );
        server.join().unwrap();
    }
}
