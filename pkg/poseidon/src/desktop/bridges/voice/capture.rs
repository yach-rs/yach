//! In-memory, bounded desktop microphone capture.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use zeus::{CaptureOutcome, LimitHit, PermissionState, VoiceCapture, VoiceDone, VoiceRefusal, VoiceToken};

const RATE: u32 = 16_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(60);

struct Recording {
    token: VoiceToken,
    recorder: Recorder,
    failed: bool,
    on_limit: Option<VoiceDone<LimitHit>>,
}

struct Recorder {
    started: Instant,
    samples: Vec<i16>,
    phase: u64,
    sum: f32,
    frames: u32,
    limit: Option<LimitHit>,
}

#[derive(Default)]
struct State {
    active: Option<Recording>,
    cancelled: Vec<VoiceToken>,
}

enum Command {
    Start(VoiceToken, VoiceDone<LimitHit>),
    Finish(VoiceToken, VoiceDone<CaptureOutcome>),
    Cancel(VoiceToken),
}

/// Capture owns a worker so stream setup and teardown never wait on the UI.
pub(super) struct CpalCapture {
    commands: mpsc::Sender<Command>,
    permission: Arc<AtomicU8>,
}

impl CpalCapture {
    pub(super) fn new() -> Option<Self> {
        #[cfg(target_os = "macos")]
        if !super::macos::declares_usage_string("NSMicrophoneUsageDescription") {
            return None;
        }
        let state = Arc::new(Mutex::new(State::default()));
        let (commands, receiver) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let permission_cache = Arc::new(AtomicU8::new(0));
        let worker_permission = Arc::clone(&permission_cache);
        thread::Builder::new()
            .name("yach-audio-capture".into())
            .spawn(move || {
                worker_permission.store(encode_permission(permission()), Ordering::Relaxed);
                worker(worker_state, receiver, |token, state| {
                    cpal::default_host()
                        .default_input_device()
                        .and_then(|device| open_stream(&device, token, state))
                })
            })
            .ok()?;
        Some(Self {
            commands,
            permission: permission_cache,
        })
    }
}

impl VoiceCapture for CpalCapture {
    fn available(&self) -> bool {
        true
    }

    fn permission(&self) -> PermissionState {
        #[cfg(target_os = "macos")]
        {
            permission()
        }
        #[cfg(not(target_os = "macos"))]
        {
            decode_permission(self.permission.load(Ordering::Relaxed))
        }
    }

    fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>) {
        let cache = Arc::clone(&self.permission);
        thread::spawn(move || {
            request_permission(
                token,
                Box::new(move |token, state| {
                    cache.store(encode_permission(state), Ordering::Relaxed);
                    done(token, state);
                }),
            )
        });
    }

    fn start(&self, token: VoiceToken, on_limit: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal> {
        self.commands
            .send(Command::Start(token, on_limit))
            .map_err(|_| VoiceRefusal::Unavailable)
    }

    fn finish(&self, token: VoiceToken, done: VoiceDone<CaptureOutcome>) {
        if let Err(error) = self.commands.send(Command::Finish(token, done))
            && let Command::Finish(token, done) = error.0
        {
            done(token, CaptureOutcome::Refused(VoiceRefusal::Unavailable));
        }
    }

    fn cancel(&self, token: VoiceToken) {
        let _ = self.commands.send(Command::Cancel(token));
    }
}

fn encode_permission(state: PermissionState) -> u8 {
    match state {
        PermissionState::Undetermined => 0,
        PermissionState::Granted => 1,
        PermissionState::Denied => 2,
    }
}

#[cfg(not(target_os = "macos"))]
fn decode_permission(state: u8) -> PermissionState {
    match state {
        1 => PermissionState::Granted,
        2 => PermissionState::Denied,
        _ => PermissionState::Undetermined,
    }
}

#[cfg(not(target_os = "macos"))]
fn permission() -> PermissionState {
    if cpal::default_host().default_input_device().is_some() {
        PermissionState::Granted
    } else {
        PermissionState::Undetermined
    }
}

#[cfg(target_os = "macos")]
fn permission() -> PermissionState {
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
    if !super::macos::declares_usage_string("NSMicrophoneUsageDescription") {
        return PermissionState::Undetermined;
    }
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return PermissionState::Undetermined;
    };
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) };
    if status == AVAuthorizationStatus::Authorized {
        PermissionState::Granted
    } else if status == AVAuthorizationStatus::Denied || status == AVAuthorizationStatus::Restricted {
        PermissionState::Denied
    } else {
        PermissionState::Undetermined
    }
}

#[cfg(not(target_os = "macos"))]
fn request_permission(token: VoiceToken, done: VoiceDone<PermissionState>) {
    done(token, permission());
}

#[cfg(target_os = "macos")]
fn request_permission(token: VoiceToken, done: VoiceDone<PermissionState>) {
    use block2::RcBlock;
    use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio};
    if !super::macos::declares_usage_string("NSMicrophoneUsageDescription") {
        done(token, PermissionState::Undetermined);
        return;
    }
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        done(token, PermissionState::Undetermined);
        return;
    };
    let done = Mutex::new(Some(done));
    let block = RcBlock::new(move |granted: objc2::runtime::Bool| {
        if let Ok(mut done) = done.lock()
            && let Some(done) = done.take()
        {
            done(
                token,
                if granted.as_bool() {
                    PermissionState::Granted
                } else {
                    PermissionState::Denied
                },
            );
        }
    });
    unsafe {
        AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &block);
    }
}

fn worker<S>(
    state: Arc<Mutex<State>>,
    receiver: mpsc::Receiver<Command>,
    open: impl Fn(VoiceToken, &Arc<Mutex<State>>) -> Option<S>,
) {
    let mut stream = None;
    loop {
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(Command::Start(token, on_limit)) => {
                drop(stream.take());
                if let Ok(mut shared) = state.lock() {
                    if let Some(previous) = shared.active.take() {
                        shared.cancelled.push(previous.token);
                    }
                    shared.cancelled.retain(|old| *old != token);
                    shared.active = Some(Recording {
                        token,
                        recorder: Recorder::new(),
                        failed: false,
                        on_limit: Some(on_limit),
                    });
                }
                stream = open(token, &state);
                if stream.is_none() {
                    fail(&state, token);
                }
            }
            Ok(Command::Cancel(token)) => {
                let mut stop = false;
                if let Ok(mut shared) = state.lock() {
                    shared.cancelled.push(token);
                    if shared.active.as_ref().is_some_and(|r| r.token == token) {
                        shared.active = None;
                        stop = true;
                    }
                }
                if stop {
                    drop(stream.take());
                }
            }
            Ok(Command::Finish(token, done)) => {
                let mut notice = None;
                let outcome = if let Ok(mut shared) = state.lock() {
                    if shared.cancelled.contains(&token) || shared.active.as_ref().is_none_or(|r| r.token != token) {
                        CaptureOutcome::Cancelled
                    } else {
                        let mut recording = shared.active.take().expect("active recording checked");
                        recording.recorder.check_time();
                        if let Some(limit) = recording.recorder.limit {
                            notice = recording.on_limit.take().map(|done| (done, limit));
                        }
                        if let Some(limit) = recording.recorder.limit {
                            CaptureOutcome::Limit(limit)
                        } else if recording.failed {
                            CaptureOutcome::Refused(VoiceRefusal::Failed)
                        } else {
                            CaptureOutcome::Wav(wav(&recording.recorder.samples))
                        }
                    }
                } else {
                    CaptureOutcome::Refused(VoiceRefusal::Failed)
                };
                if !matches!(outcome, CaptureOutcome::Cancelled) {
                    drop(stream.take());
                }
                if let Some((callback, limit)) = notice {
                    callback(token, limit);
                }
                done(token, outcome);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let notice = state.lock().ok().and_then(|mut state| {
            let recording = state.active.as_mut()?;
            recording.recorder.check_time();
            let limit = recording.recorder.limit?;
            recording
                .on_limit
                .take()
                .map(|done| (done, recording.token, limit))
        });
        if let Some((done, token, limit)) = notice {
            drop(stream.take());
            done(token, limit);
        }
    }
}

fn fail(state: &Arc<Mutex<State>>, token: VoiceToken) {
    if let Ok(mut state) = state.lock()
        && let Some(recording) = state.active.as_mut().filter(|r| r.token == token)
    {
        recording.recorder.samples.clear();
        recording.failed = true;
    }
}

fn open_stream(device: &cpal::Device, token: VoiceToken, state: &Arc<Mutex<State>>) -> Option<cpal::Stream> {
    let supported = device.default_input_config().ok()?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    if channels == 0 || rate == 0 {
        return None;
    }
    macro_rules! input {
        ($ty:ty, $convert:expr) => {{
            let data_state = Arc::clone(state);
            let error_state = Arc::clone(state);
            device
                .build_input_stream(
                    config,
                    move |data: &[$ty], _| {
                        samples(&data_state, token, data.iter().copied().map($convert), channels, rate);
                    },
                    move |_| fail(&error_state, token),
                    None,
                )
                .ok()?
        }};
    }
    let stream = match format {
        cpal::SampleFormat::I8 => input!(i8, |v: i8| f32::from(v) / 128.0),
        cpal::SampleFormat::I16 => input!(i16, |v: i16| f32::from(v) / 32768.0),
        cpal::SampleFormat::I24 => input!(cpal::I24, |v: cpal::I24| v.inner() as f32 / 8388608.0),
        cpal::SampleFormat::I32 => input!(i32, |v: i32| v as f32 / 2147483648.0),
        cpal::SampleFormat::I64 => input!(i64, |v: i64| v as f32 / 9223372036854775808.0),
        cpal::SampleFormat::U8 => input!(u8, |v: u8| (f32::from(v) - 128.0) / 128.0),
        cpal::SampleFormat::U16 => input!(u16, |v: u16| (f32::from(v) - 32768.0) / 32768.0),
        cpal::SampleFormat::U32 => input!(u32, |v: u32| (v as f32 - 2147483648.0) / 2147483648.0),
        cpal::SampleFormat::U64 => input!(u64, |v: u64| (v as f32 - 9223372036854775808.0) / 9223372036854775808.0),
        cpal::SampleFormat::F32 => input!(f32, |v: f32| v),
        cpal::SampleFormat::F64 => input!(f64, |v: f64| v as f32),
        _ => return None,
    };
    stream.play().ok()?;
    Some(stream)
}

fn samples(state: &Arc<Mutex<State>>, token: VoiceToken, input: impl Iterator<Item = f32>, channels: usize, rate: u32) {
    if let Ok(mut state) = state.lock()
        && let Some(recording) = state
            .active
            .as_mut()
            .filter(|r| r.token == token && !r.failed)
    {
        recording
            .recorder
            .push(&input.collect::<Vec<_>>(), channels, rate);
    }
}

impl Recorder {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            samples: Vec::new(),
            phase: 0,
            sum: 0.0,
            frames: 0,
            limit: None,
        }
    }

    fn check_time(&mut self) {
        if self.limit.is_none() && self.started.elapsed() >= MAX_TIME {
            self.samples.clear();
            self.limit = Some(LimitHit::Time);
        }
    }

    fn push(&mut self, input: &[f32], channels: usize, rate: u32) {
        self.check_time();
        if self.limit.is_some() || channels == 0 || rate == 0 {
            return;
        }
        for frame in input.chunks_exact(channels) {
            let mono = frame.iter().sum::<f32>() / channels as f32;
            self.sum += mono;
            self.frames += 1;
            self.phase += u64::from(RATE);
            let average = self.sum / self.frames as f32;
            while self.phase >= u64::from(rate) {
                self.phase -= u64::from(rate);
                if (self.samples.len() + 1) * 2 + 44 >= MAX_BYTES {
                    self.samples.clear();
                    self.limit = Some(LimitHit::Bytes);
                    return;
                }
                self.samples
                    .push((average.clamp(-1.0, 1.0) * 32767.0) as i16);
                self.sum = 0.0;
                self.frames = 0;
            }
        }
    }
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let size = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_stereo_and_resamples() {
        let mut recorder = Recorder::new();
        recorder.push(&[1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 0.5, 0.5], 2, 32_000);
        assert_eq!(recorder.samples, [16383, -8191]);
    }

    #[test]
    fn downsampling_attenuates_high_frequencies_and_preserves_voice() {
        let amplitude = |frequency: f32| {
            let input: Vec<f32> = (0..4_800)
                .map(|i| (std::f32::consts::TAU * frequency * i as f32 / 48_000.0).sin())
                .collect();
            let mut recorder = Recorder::new();
            // Exercise filter state across callback boundaries.
            for chunk in input.chunks(127) {
                recorder.push(chunk, 1, 48_000);
            }
            let mean_square = recorder
                .samples
                .iter()
                .map(|&s| (s as f32 / 32767.0).powi(2))
                .sum::<f32>()
                / recorder.samples.len() as f32;
            (2.0 * mean_square).sqrt()
        };
        assert!(amplitude(10_000.0) < 0.55);
        assert!((amplitude(1_000.0) - 1.0).abs() < 0.02);
    }

    #[test]
    fn writes_pcm_wav_header_and_samples() {
        let bytes = wav(&[1, -2]);
        assert_eq!(&bytes[..12], b"RIFF\x28\0\0\0WAVE");
        assert_eq!(&bytes[24..28], &16_000_u32.to_le_bytes());
        assert_eq!(&bytes[40..], &[4, 0, 0, 0, 1, 0, 254, 255]);
    }

    #[test]
    fn limits_discard_samples() {
        let mut time = Recorder::new();
        time.samples.push(1);
        time.started -= MAX_TIME;
        time.check_time();
        assert_eq!(time.limit, Some(LimitHit::Time));
        assert!(time.samples.is_empty());
        let mut bytes = Recorder::new();
        bytes.samples.resize((MAX_BYTES - 44) / 2 - 1, 1);
        bytes.push(&[0.5], 1, RATE);
        assert_eq!(bytes.limit, Some(LimitHit::Bytes));
        assert!(bytes.samples.is_empty());
    }

    #[test]
    fn fake_worker_isolates_tokens_and_cancellation() {
        let state = Arc::new(Mutex::new(State::default()));
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || worker(state, rx, |_, _| Some(())));
        let (results, received) = mpsc::channel();
        assert!(
            tx.send(Command::Start(VoiceToken(1), Box::new(|_, _| {})))
                .is_ok()
        );
        assert!(
            tx.send(Command::Start(VoiceToken(2), Box::new(|_, _| {})))
                .is_ok()
        );
        let first = results.clone();
        assert!(
            tx.send(Command::Finish(
                VoiceToken(1),
                Box::new(move |token, outcome| {
                    assert!(first.send((token, outcome)).is_ok());
                })
            ))
            .is_ok()
        );
        assert!(tx.send(Command::Cancel(VoiceToken(1))).is_ok());
        let second = results.clone();
        assert!(
            tx.send(Command::Finish(
                VoiceToken(2),
                Box::new(move |token, outcome| {
                    assert!(second.send((token, outcome)).is_ok());
                })
            ))
            .is_ok()
        );
        assert!(
            tx.send(Command::Start(VoiceToken(3), Box::new(|_, _| {})))
                .is_ok()
        );
        assert!(tx.send(Command::Cancel(VoiceToken(3))).is_ok());
        assert!(
            tx.send(Command::Finish(
                VoiceToken(3),
                Box::new(move |token, outcome| {
                    assert!(results.send((token, outcome)).is_ok());
                })
            ))
            .is_ok()
        );
        let (token, outcome) = received.recv().unwrap();
        assert_eq!(token, VoiceToken(1));
        assert!(matches!(outcome, CaptureOutcome::Cancelled));
        let (token, outcome) = received.recv().unwrap();
        assert_eq!(token, VoiceToken(2));
        assert!(matches!(outcome, CaptureOutcome::Wav(_)));
        let (token, outcome) = received.recv().unwrap();
        assert_eq!(token, VoiceToken(3));
        assert!(matches!(outcome, CaptureOutcome::Cancelled));
        drop(tx);
        handle.join().unwrap();
    }

    #[test]
    fn fake_worker_reports_and_retains_limit() {
        let state = Arc::new(Mutex::new(State::default()));
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            worker(state, rx, |_, state| {
                let mut state = state.lock().unwrap();
                let recorder = &mut state.active.as_mut().unwrap().recorder;
                recorder.samples.resize((MAX_BYTES - 44) / 2 - 1, 1);
                recorder.push(&[0.0], 1, RATE);
                Some(())
            })
        });
        let (notice, noticed) = mpsc::channel();
        assert!(
            tx.send(Command::Start(
                VoiceToken(4),
                Box::new(move |token, limit| {
                    assert!(notice.send((token, limit)).is_ok());
                })
            ))
            .is_ok()
        );
        assert_eq!(noticed.recv().unwrap(), (VoiceToken(4), LimitHit::Bytes));
        let (done, result) = mpsc::channel();
        assert!(
            tx.send(Command::Finish(
                VoiceToken(4),
                Box::new(move |token, outcome| {
                    assert!(done.send((token, outcome)).is_ok());
                })
            ))
            .is_ok()
        );
        let (token, outcome) = result.recv().unwrap();
        assert_eq!(token, VoiceToken(4));
        assert!(matches!(outcome, CaptureOutcome::Limit(LimitHit::Bytes)));
        drop(tx);
        handle.join().unwrap();
    }
}
