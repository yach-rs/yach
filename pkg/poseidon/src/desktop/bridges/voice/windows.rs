//! Windows system voice bridge.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use windows::Foundation::TypedEventHandler;
use windows::Media::SpeechRecognition::{
    SpeechContinuousRecognitionSession, SpeechRecognitionResultStatus, SpeechRecognizer,
};
use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;
use zeus::{
    DictationOutcome, LimitHit, PermissionState, SpeechEnd, VoiceDictation, VoiceDone, VoiceRefusal, VoiceSpeech,
    VoiceToken,
};

const DICTATION_TEXT_LIMIT: usize = 4 * 1024 * 1024;

/// Accumulates only the result for the currently active recognition session.
struct DictationText {
    token: VoiceToken,
    text: String,
    limited: bool,
}

impl DictationText {
    fn new(token: VoiceToken) -> Self {
        Self {
            token,
            text: String::new(),
            limited: false,
        }
    }

    fn append(&mut self, token: VoiceToken, fragment: &str) -> Option<LimitHit> {
        if self.token != token || self.limited {
            return None;
        }
        // Windows owns the audio; Yach bounds its buffered UTF-8 recognition text.
        if self.text.len().saturating_add(fragment.len()) >= DICTATION_TEXT_LIMIT {
            self.text.clear();
            self.limited = true;
            return Some(LimitHit::Bytes);
        }
        self.text.push_str(fragment);
        None
    }
}

enum DictationControl {
    Finish(VoiceDone<DictationOutcome>),
    Cancel,
}

struct DictationHold {
    text: DictationText,
    on_limit: Option<VoiceDone<LimitHit>>,
    limit: Option<LimitHit>,
    cancelled: bool,
    ended: bool,
    finishing: bool,
    failure: Option<VoiceRefusal>,
    session: Option<SpeechContinuousRecognitionSession>,
}

struct ActiveDictation {
    token: VoiceToken,
    sender: Sender<DictationControl>,
    hold: Arc<Mutex<DictationHold>>,
}

/// Windows recognition is owned by a worker for each press-and-hold session.
pub(super) struct WindowsDictation {
    active: Mutex<Option<ActiveDictation>>,
    permission: Arc<AtomicU8>,
}

impl WindowsDictation {
    pub(super) fn new() -> Option<Self> {
        SpeechRecognizer::SystemSpeechLanguage().ok()?;
        Some(Self {
            active: Mutex::new(None),
            permission: Arc::new(AtomicU8::new(0)),
        })
    }
}

impl VoiceDictation for WindowsDictation {
    fn available(&self) -> bool {
        SpeechRecognizer::SystemSpeechLanguage().is_ok()
    }

    fn permission(&self) -> PermissionState {
        if self.permission.load(Ordering::Acquire) == 1 {
            PermissionState::Denied
        } else {
            PermissionState::Undetermined
        }
    }

    fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>) {
        let permission = self.permission.clone();
        thread::spawn(move || {
            let state = match SpeechRecognizer::new().and_then(|recognizer| {
                let result = recognizer.CompileConstraintsAsync()?.join();
                let _ = recognizer.Close();
                result
            }) {
                Err(error) if privacy_error(&error) => {
                    permission.store(1, Ordering::Release);
                    PermissionState::Denied
                }
                _ => PermissionState::Undetermined,
            };
            done(token, state);
        });
    }

    fn start(&self, token: VoiceToken, on_limit: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal> {
        if self.permission() == PermissionState::Denied {
            return Err(VoiceRefusal::PermissionDenied);
        }
        let mut active = self.active.lock().map_err(|_| VoiceRefusal::Failed)?;
        if active.is_some() {
            return Err(VoiceRefusal::Unavailable);
        }
        let hold = Arc::new(Mutex::new(DictationHold {
            text: DictationText::new(token),
            on_limit: Some(on_limit),
            limit: None,
            cancelled: false,
            ended: false,
            finishing: false,
            failure: None,
            session: None,
        }));
        let (sender, receiver) = mpsc::channel();
        let worker_hold = hold.clone();
        let permission = self.permission.clone();
        thread::Builder::new()
            .spawn(move || dictation_worker(token, worker_hold, receiver, permission))
            .map_err(|_| VoiceRefusal::Failed)?;
        let timer_hold = hold.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(60));
            dictation_limit(&timer_hold, token, LimitHit::Time);
        });
        *active = Some(ActiveDictation { token, sender, hold });
        Ok(())
    }

    fn finish(&self, token: VoiceToken, done: VoiceDone<DictationOutcome>) {
        let active = self.active.lock().ok().and_then(|mut active| {
            if active.as_ref().is_some_and(|hold| hold.token == token) {
                active.take()
            } else {
                None
            }
        });
        match active {
            Some(active) => {
                if let Err(error) = active.sender.send(DictationControl::Finish(done)) {
                    if let DictationControl::Finish(done) = error.0 {
                        done(token, DictationOutcome::Refused(VoiceRefusal::Failed));
                    }
                }
            }
            None => done(token, DictationOutcome::Cancelled),
        }
    }

    fn cancel(&self, token: VoiceToken) {
        let active = self.active.lock().ok().and_then(|mut active| {
            if active.as_ref().is_some_and(|hold| hold.token == token) {
                active.take()
            } else {
                None
            }
        });
        if let Some(active) = active {
            let session = active.hold.lock().ok().and_then(|mut hold| {
                hold.cancelled = true;
                hold.text.text.clear();
                hold.session.clone()
            });
            if let Some(session) = session {
                let _ = session.CancelAsync();
            }
            let _ = active.sender.send(DictationControl::Cancel);
        }
    }
}

fn privacy_error(error: &windows::core::Error) -> bool {
    error.code().0 as u32 == 0x80045509
}

fn dictation_limit(hold: &Arc<Mutex<DictationHold>>, token: VoiceToken, hit: LimitHit) {
    let (callback, session) = match hold.lock() {
        Ok(mut state) if !state.ended && !state.cancelled && state.limit.is_none() => {
            state.limit = Some(hit);
            state.text.text.clear();
            (state.on_limit.take(), state.session.clone())
        }
        _ => return,
    };
    if let Some(session) = session {
        let _ = session.CancelAsync();
    }
    if let Some(callback) = callback {
        callback(token, hit);
    }
}

fn dictation_fragment(hold: &Arc<Mutex<DictationHold>>, token: VoiceToken, fragment: &str) {
    let (callback, session) = match hold.lock() {
        Ok(mut state) if !state.ended && !state.cancelled && state.limit.is_none() => {
            if state.text.append(token, fragment).is_none() {
                return;
            }
            state.limit = Some(LimitHit::Bytes);
            (state.on_limit.take(), state.session.clone())
        }
        _ => return,
    };
    if let Some(session) = session {
        let _ = session.CancelAsync();
    }
    if let Some(callback) = callback {
        callback(token, LimitHit::Bytes);
    }
}

fn dictation_worker(
    token: VoiceToken,
    hold: Arc<Mutex<DictationHold>>,
    receiver: Receiver<DictationControl>,
    permission: Arc<AtomicU8>,
) {
    let setup = (|| -> windows::core::Result<(SpeechRecognizer, SpeechContinuousRecognitionSession)> {
        let recognizer = SpeechRecognizer::new()?;
        let compilation = recognizer.CompileConstraintsAsync()?.join()?;
        if compilation.Status()? != SpeechRecognitionResultStatus::Success {
            if let Ok(mut state) = hold.lock() {
                state.failure = Some(VoiceRefusal::Unavailable);
            }
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        let session = recognizer.ContinuousRecognitionSession()?;
        let results = Arc::downgrade(&hold);
        session.ResultGenerated(&TypedEventHandler::new(
            move |_,
                  args: windows::core::Ref<
                '_,
                windows::Media::SpeechRecognition::SpeechContinuousRecognitionResultGeneratedEventArgs,
            >| {
                let Some(results) = results.upgrade() else {
                    return Ok(());
                };
                if let Some(args) = args.as_ref() {
                    let result = args.Result()?;
                    if result.Status()? == SpeechRecognitionResultStatus::Success {
                        let fragment = result.Text()?.to_string_lossy();
                        dictation_fragment(&results, token, &fragment);
                    } else if let Ok(mut state) = results.lock() {
                        if !state.ended && !state.cancelled && state.limit.is_none() {
                            state.failure = Some(
                                if result.Status()? == SpeechRecognitionResultStatus::MicrophoneUnavailable {
                                    VoiceRefusal::Unavailable
                                } else {
                                    VoiceRefusal::Failed
                                },
                            );
                        }
                    }
                }
                Ok(())
            },
        ))?;
        let completed = Arc::downgrade(&hold);
        session.Completed(&TypedEventHandler::new(
            move |_,
                  args: windows::core::Ref<
                '_,
                windows::Media::SpeechRecognition::SpeechContinuousRecognitionCompletedEventArgs,
            >| {
                if let Some(hold) = completed.upgrade() {
                    let status = args.as_ref().and_then(|args| args.Status().ok());
                    if let Ok(mut state) = hold.lock() {
                        if !state.finishing && !state.cancelled && state.limit.is_none() {
                            state.failure = Some(
                                if status == Some(SpeechRecognitionResultStatus::MicrophoneUnavailable) {
                                    VoiceRefusal::Unavailable
                                } else {
                                    VoiceRefusal::Failed
                                },
                            );
                        }
                    }
                }
                Ok(())
            },
        ))?;
        if let Ok(mut state) = hold.lock() {
            state.session = Some(session.clone());
        }
        if hold
            .lock()
            .map(|state| state.cancelled || state.limit.is_some())
            .unwrap_or(true)
        {
            return Ok((recognizer, session));
        }
        session.StartAsync()?.join()?;
        Ok((recognizer, session))
    })();
    if let Err(error) = &setup {
        if let Ok(mut state) = hold.lock() {
            state.ended = true;
            if state.failure.is_none() {
                state.failure = Some(if privacy_error(error) {
                    permission.store(1, Ordering::Release);
                    VoiceRefusal::PermissionDenied
                } else {
                    VoiceRefusal::Failed
                });
            }
        }
    }
    match receiver.recv() {
        Ok(DictationControl::Finish(done)) => {
            if let Ok((_, session)) = &setup {
                let limited = hold
                    .lock()
                    .map(|mut state| {
                        state.finishing = true;
                        state.limit.is_some() || state.cancelled
                    })
                    .unwrap_or(true);
                if !limited
                    && session
                        .StopAsync()
                        .and_then(|action| action.join())
                        .is_err()
                {
                    if let Ok(mut state) = hold.lock() {
                        state.failure = Some(VoiceRefusal::Failed);
                    }
                }
            }
            let outcome = match hold.lock() {
                Ok(mut state) => {
                    state.ended = true;
                    if let Some(hit) = state.limit {
                        DictationOutcome::Limit(hit)
                    } else if state.cancelled {
                        DictationOutcome::Cancelled
                    } else if let Some(failure) = state.failure {
                        DictationOutcome::Refused(failure)
                    } else {
                        DictationOutcome::Text(std::mem::take(&mut state.text.text))
                    }
                }
                Err(_) => DictationOutcome::Refused(VoiceRefusal::Failed),
            };
            done(token, outcome);
        }
        Ok(DictationControl::Cancel) | Err(_) => {}
    }
    if let Ok((recognizer, _)) = setup {
        let _ = recognizer.Close();
    }
}

/// Interleaved PCM samples from the synthesizer's RIFF stream.
struct Wave {
    channels: u16,
    sample_rate: u32,
    samples: Vec<f32>,
}

impl Wave {
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
            return None;
        }
        let mut offset = 12usize;
        let mut format = None;
        let mut audio = None;
        while offset.checked_add(8)? <= bytes.len() {
            let id = bytes.get(offset..offset + 4)?;
            let len = u32::from_le_bytes(bytes.get(offset + 4..offset + 8)?.try_into().ok()?) as usize;
            let start = offset.checked_add(8)?;
            let end = start.checked_add(len)?;
            let chunk = bytes.get(start..end)?;
            if id == b"fmt " && chunk.len() >= 16 {
                let encoding = u16::from_le_bytes(chunk[0..2].try_into().ok()?);
                let channels = u16::from_le_bytes(chunk[2..4].try_into().ok()?);
                let rate = u32::from_le_bytes(chunk[4..8].try_into().ok()?);
                let bits = u16::from_le_bytes(chunk[14..16].try_into().ok()?);
                format = Some((encoding, channels, rate, bits));
            } else if id == b"data" {
                audio = Some(chunk);
            }
            offset = end.checked_add(len % 2)?;
        }
        let (encoding, channels, sample_rate, bits) = format?;
        if channels == 0 || sample_rate == 0 {
            return None;
        }
        let audio = audio?;
        let samples: Vec<f32> = match (encoding, bits) {
            (1, 16) if audio.len() % 2 == 0 => audio
                .chunks_exact(2)
                .map(|sample| f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0)
                .collect(),
            (3, 32) if audio.len() % 4 == 0 => audio
                .chunks_exact(4)
                .map(|sample| f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]))
                .collect(),
            _ => return None,
        };
        if samples.len() % usize::from(channels) != 0 || samples.iter().any(|sample| !sample.is_finite()) {
            return None;
        }
        Some(Self {
            channels,
            sample_rate,
            samples,
        })
    }
}

enum SpeechControl {
    Speak {
        token: VoiceToken,
        utterances: Vec<String>,
        done: VoiceDone<SpeechEnd>,
    },
    Stop,
}

/// Serializes system synthesis and output playback on a dedicated worker.
pub(super) struct WindowsSpeech {
    sender: Sender<SpeechControl>,
}

impl WindowsSpeech {
    pub(super) fn new() -> Option<Self> {
        if SpeechSynthesizer::AllVoices().ok()?.Size().ok()? == 0 {
            return None;
        }
        SpeechSynthesizer::new().ok()?;
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || speech_worker(receiver))
            .ok()?;
        Some(Self { sender })
    }
}

impl VoiceSpeech for WindowsSpeech {
    fn available(&self) -> bool {
        true
    }

    fn speak(&self, token: VoiceToken, utterances: Vec<String>, done: VoiceDone<SpeechEnd>) {
        if let Err(error) = self.sender.send(SpeechControl::Speak {
            token,
            utterances,
            done,
        }) && let SpeechControl::Speak { token, done, .. } = error.0
        {
            done(token, SpeechEnd::Failed);
        }
    }

    fn stop(&self) {
        let _ = self.sender.send(SpeechControl::Stop);
    }
}

/// Returns the newest pending command, stopping superseded requests in order.
fn latest_control(receiver: &Receiver<SpeechControl>) -> Option<SpeechControl> {
    let mut pending = None;
    loop {
        match receiver.try_recv() {
            Ok(command) => {
                if let Some(SpeechControl::Speak { token, done, .. }) = pending.replace(command) {
                    done(token, SpeechEnd::Stopped);
                }
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return pending,
        }
    }
}

fn speech_worker(receiver: Receiver<SpeechControl>) {
    let synthesizer = SpeechSynthesizer::new().ok();
    let mut pending = None;
    loop {
        let command = match pending.take().or_else(|| receiver.recv().ok()) {
            Some(command) => command,
            None => break,
        };
        let SpeechControl::Speak {
            token,
            utterances,
            done,
        } = command
        else {
            continue;
        };
        let mut end = SpeechEnd::Finished;
        for utterance in utterances {
            if let Some(command) = latest_control(&receiver) {
                pending = Some(command);
                end = SpeechEnd::Stopped;
                break;
            }
            let wave = synthesizer
                .as_ref()
                .and_then(|synth| synthesize(synth, &utterance));
            if let Some(command) = latest_control(&receiver) {
                pending = Some(command);
                end = SpeechEnd::Stopped;
                break;
            }
            let Some(wave) = wave else {
                end = SpeechEnd::Failed;
                break;
            };
            match play_wave(wave, &receiver) {
                Ok(Some(command)) => {
                    pending = Some(command);
                    end = SpeechEnd::Stopped;
                    break;
                }
                Ok(None) => {}
                Err(()) => {
                    end = SpeechEnd::Failed;
                    break;
                }
            }
        }
        done(token, end);
    }
}

fn synthesize(synthesizer: &SpeechSynthesizer, text: &str) -> Option<Wave> {
    let stream = synthesizer
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))
        .ok()?
        .join()
        .ok()?;
    let size = u32::try_from(stream.Size().ok()?).ok()?;
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let mut bytes = vec![0; size as usize];
    let loaded = reader.LoadAsync(size).ok()?.join().ok()?;
    let result = if loaded == size && reader.ReadBytes(&mut bytes).is_ok() {
        Wave::decode(&bytes)
    } else {
        None
    };
    let _ = stream.Close();
    result
}

fn play_wave(wave: Wave, receiver: &Receiver<SpeechControl>) -> Result<Option<SpeechControl>, ()> {
    let device = cpal::default_host().default_output_device().ok_or(())?;
    let supported = device.default_output_config().map_err(|_| ())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let (finished, completion) = mpsc::channel();
    let stream = match format {
        cpal::SampleFormat::F32 => output_stream::<f32>(&device, &config, wave, finished),
        cpal::SampleFormat::I16 => output_stream::<i16>(&device, &config, wave, finished),
        cpal::SampleFormat::U16 => output_stream::<u16>(&device, &config, wave, finished),
        _ => return Err(()),
    }?;
    stream.play().map_err(|_| ())?;
    loop {
        if let Some(command) = latest_control(receiver) {
            return Ok(Some(command));
        }
        match completion.recv_timeout(Duration::from_millis(20)) {
            Ok(success) => return if success { Ok(None) } else { Err(()) },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(()),
        }
    }
}

fn output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    wave: Wave,
    finished: Sender<bool>,
) -> Result<cpal::Stream, ()>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let output_channels = usize::from(config.channels);
    let input_channels = usize::from(wave.channels);
    let input_frames = wave.samples.len() / input_channels;
    let output_rate = u64::from(config.sample_rate.0);
    let input_rate = u64::from(wave.sample_rate);
    let mut output_frame = 0u64;
    let mut notified = false;
    let errors = finished.clone();
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                for frame in output.chunks_mut(output_channels) {
                    let source = (output_frame.saturating_mul(input_rate) / output_rate) as usize;
                    for (channel, sample) in frame.iter_mut().enumerate() {
                        let value = if source < input_frames {
                            wave.samples[source * input_channels + channel.min(input_channels - 1)]
                        } else {
                            0.0
                        };
                        *sample = T::from_sample(value);
                    }
                    output_frame = output_frame.saturating_add(1);
                    if source >= input_frames && !notified {
                        notified = true;
                        let _ = finished.send(true);
                    }
                }
            },
            move |_| {
                let _ = errors.send(false);
            },
            None,
        )
        .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_results_from_another_token() {
        let mut text = DictationText::new(VoiceToken(1));
        assert_eq!(text.append(VoiceToken(2), "ignored"), None);
        assert!(text.text.is_empty());
    }

    #[test]
    fn privacy_hresult_is_distinguished_from_other_failures() {
        let privacy = windows::core::Error::from_hresult(windows::core::HRESULT(0x80045509u32 as i32));
        let other = windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32));
        assert!(privacy_error(&privacy));
        assert!(!privacy_error(&other));
    }

    #[test]
    fn limit_notifies_once_and_discards_recognized_text() {
        let (sender, receiver) = mpsc::channel();
        let hold = Arc::new(Mutex::new(DictationHold {
            text: DictationText::new(VoiceToken(9)),
            on_limit: Some(Box::new(move |token, hit| {
                let _ = sender.send((token, hit));
            })),
            limit: None,
            cancelled: false,
            ended: false,
            finishing: false,
            failure: None,
            session: None,
        }));
        hold.lock().unwrap().text.append(VoiceToken(9), "discarded");
        dictation_limit(&hold, VoiceToken(9), LimitHit::Time);
        dictation_limit(&hold, VoiceToken(9), LimitHit::Bytes);
        assert_eq!(receiver.recv().unwrap(), (VoiceToken(9), LimitHit::Time));
        assert!(receiver.try_recv().is_err());
        assert!(hold.lock().unwrap().text.text.is_empty());
    }

    #[test]
    fn reaching_byte_limit_discards_text_and_late_results() {
        let mut text = DictationText::new(VoiceToken(1));
        assert_eq!(text.append(VoiceToken(1), "é"), None);
        let remainder = "a".repeat(DICTATION_TEXT_LIMIT - 2);
        assert_eq!(text.append(VoiceToken(1), &remainder), Some(LimitHit::Bytes));
        assert_eq!(text.append(VoiceToken(1), "late"), None);
        assert!(text.text.is_empty());
    }

    #[test]
    fn decodes_sixteen_bit_pcm_wave() {
        let bytes = [
            b'R', b'I', b'F', b'F', 40, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16, 0, 0, 0, 1, 0, 1,
            0, 0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0, b'd', b'a', b't', b'a', 4, 0, 0, 0, 0, 0x80, 0, 0x40,
        ];
        let wave = Wave::decode(&bytes).unwrap();
        assert_eq!((wave.channels, wave.sample_rate), (1, 16_000));
        assert_eq!(wave.samples, [-1.0, 0.5]);
    }

    #[test]
    fn rejects_truncated_wave() {
        assert!(Wave::decode(b"RIFF\0\0\0\0WAVEfmt ").is_none());
    }

    #[test]
    fn latest_speech_command_stops_superseded_request() {
        let (sender, receiver) = mpsc::channel();
        let (events, completions) = mpsc::channel();
        sender
            .send(SpeechControl::Speak {
                token: VoiceToken(7),
                utterances: vec!["first".into()],
                done: Box::new(move |token, end| {
                    let _ = events.send((token, end));
                }),
            })
            .unwrap();
        sender.send(SpeechControl::Stop).unwrap();
        assert!(matches!(latest_control(&receiver), Some(SpeechControl::Stop)));
        assert_eq!(completions.recv().unwrap(), (VoiceToken(7), SpeechEnd::Stopped));
    }
}
