//! macOS voice services.

use std::collections::VecDeque;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{
    AVAudioEngine, AVAudioPCMBuffer, AVAudioTime, AVSpeechBoundary, AVSpeechSynthesisVoice, AVSpeechSynthesizer,
    AVSpeechUtterance,
};
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask, SFSpeechRecognizer,
    SFSpeechRecognizerAuthorizationStatus,
};
use zeus::{
    DictationOutcome, LimitHit, PermissionState, SpeechEnd, VoiceDictation, VoiceDone, VoiceRefusal, VoiceSpeech,
    VoiceToken,
};

pub(super) fn declares_usage_string(key: &str) -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str(key))
        .and_then(|value| {
            value
                .downcast_ref::<NSString>()
                .map(|s| !s.to_string().trim().is_empty())
        })
        .unwrap_or(false)
}

const MICROPHONE_USAGE: &str = "NSMicrophoneUsageDescription";
const SPEECH_USAGE: &str = "NSSpeechRecognitionUsageDescription";

fn usage_strings_present(check: impl Fn(&str) -> bool) -> bool {
    check(MICROPHONE_USAGE) && check(SPEECH_USAGE)
}

fn dictation_permission() -> PermissionState {
    if !usage_strings_present(declares_usage_string) {
        return PermissionState::Undetermined;
    }
    unsafe {
        let Some(audio) = AVMediaTypeAudio else {
            return PermissionState::Undetermined;
        };
        let speech = SFSpeechRecognizer::authorizationStatus();
        let microphone = AVCaptureDevice::authorizationStatusForMediaType(audio);
        if speech == SFSpeechRecognizerAuthorizationStatus::Denied
            || speech == SFSpeechRecognizerAuthorizationStatus::Restricted
            || microphone == AVAuthorizationStatus::Denied
            || microphone == AVAuthorizationStatus::Restricted
        {
            PermissionState::Denied
        } else if speech == SFSpeechRecognizerAuthorizationStatus::Authorized
            && microphone == AVAuthorizationStatus::Authorized
        {
            PermissionState::Granted
        } else {
            PermissionState::Undetermined
        }
    }
}

/// One worker owns each dictation hold and all of its native objects.
pub(super) struct MacDictation {
    hold: Mutex<Option<(VoiceToken, Sender<HoldCommand>)>>,
}

impl MacDictation {
    pub(super) fn new() -> Option<Self> {
        if !usage_strings_present(declares_usage_string) {
            return None;
        }
        let available = autoreleasepool(|_| unsafe { SFSpeechRecognizer::new().isAvailable() });
        available.then(|| Self { hold: Mutex::new(None) })
    }
}

impl Drop for MacDictation {
    fn drop(&mut self) {
        if let Ok(hold) = self.hold.get_mut() {
            if let Some((_, sender)) = hold.take() {
                let _ = sender.send(HoldCommand::Cancel);
            }
        }
    }
}

impl VoiceDictation for MacDictation {
    fn available(&self) -> bool {
        usage_strings_present(declares_usage_string)
    }
    fn permission(&self) -> PermissionState {
        dictation_permission()
    }
    fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>) {
        if !usage_strings_present(declares_usage_string) {
            done(token, PermissionState::Undetermined);
            return;
        }
        thread::spawn(move || {
            autoreleasepool(|_| unsafe {
                let Some(audio) = AVMediaTypeAudio else {
                    done(token, PermissionState::Undetermined);
                    return;
                };
                let (tx, rx) = mpsc::channel();
                let callback = RcBlock::new(move |status| {
                    let _ = tx.send(status);
                });
                SFSpeechRecognizer::requestAuthorization(&callback);
                if rx.recv().is_err() {
                    done(token, PermissionState::Undetermined);
                    return;
                }
                let (tx, rx) = mpsc::channel();
                let callback = RcBlock::new(move |granted| {
                    let _ = tx.send(granted);
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &callback);
                if rx.recv().is_err() {
                    done(token, PermissionState::Undetermined);
                    return;
                }
                done(token, dictation_permission());
            })
        });
    }
    fn start(&self, token: VoiceToken, on_limit: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal> {
        if !self.available() {
            return Err(VoiceRefusal::Unavailable);
        }
        match dictation_permission() {
            PermissionState::Denied => return Err(VoiceRefusal::PermissionDenied),
            PermissionState::Undetermined => return Err(VoiceRefusal::PermissionUndetermined),
            PermissionState::Granted => {}
        }
        let mut hold = self.hold.lock().unwrap();
        if let Some((_, previous)) = hold.take() {
            let _ = previous.send(HoldCommand::Cancel);
        }
        let (sender, receiver) = mpsc::channel();
        let worker_sender = sender.clone();
        thread::Builder::new()
            .name("yach-mac-dictation".into())
            .spawn(move || spawn_hold(token, on_limit, receiver, worker_sender))
            .map_err(|_| VoiceRefusal::Failed)?;
        *hold = Some((token, sender));
        Ok(())
    }
    fn finish(&self, token: VoiceToken, done: VoiceDone<DictationOutcome>) {
        let mut hold = self.hold.lock().unwrap();
        if hold.as_ref().is_some_and(|(active, _)| *active == token) {
            let (_, sender) = hold.take().unwrap();
            drop(hold);
            if let Err(error) = sender.send(HoldCommand::Finish(done)) {
                if let HoldCommand::Finish(done) = error.0 {
                    done(token, DictationOutcome::Refused(VoiceRefusal::Failed));
                }
            }
        } else {
            drop(hold);
            done(token, DictationOutcome::Cancelled);
        }
    }
    fn cancel(&self, token: VoiceToken) {
        let mut hold = self.hold.lock().unwrap();
        if hold.as_ref().is_some_and(|(active, _)| *active == token) {
            let (_, sender) = hold.take().unwrap();
            let _ = sender.send(HoldCommand::Cancel);
        }
    }
}

enum HoldCommand {
    Finish(VoiceDone<DictationOutcome>),
    Cancel,
    Limit(LimitHit),
}

// SAFETY: Apple's live-audio speech recognition sample appends buffers to the
// retained request from the audio tap. The tap is removed before ending audio.
struct TapRequest(Retained<SFSpeechAudioBufferRecognitionRequest>);
unsafe impl Send for TapRequest {}

impl TapRequest {
    unsafe fn append(&self, buffer: &AVAudioPCMBuffer) {
        unsafe { self.0.appendAudioPCMBuffer(buffer) };
    }
}

fn install_tap(
    engine: &AVAudioEngine,
    request: &Retained<SFSpeechAudioBufferRecognitionRequest>,
    commands: Sender<HoldCommand>,
    stopped: Arc<AtomicUsize>,
) {
    unsafe {
        let input = engine.inputNode();
        let format = input.outputFormatForBus(0);
        let description = format.streamDescription();
        let bytes_per_frame = description.as_ref().mBytesPerFrame as usize
            * if format.isInterleaved() {
                1
            } else {
                format.channelCount() as usize
            };
        let bytes = AtomicUsize::new(0);
        let request = TapRequest(request.clone());
        let block = RcBlock::new(move |buffer: NonNull<AVAudioPCMBuffer>, _time: NonNull<AVAudioTime>| {
            if stopped.load(Ordering::Acquire) != 0 {
                return;
            }
            let buffer = buffer.as_ref();
            let added = (buffer.frameLength() as usize).saturating_mul(bytes_per_frame);
            if bytes
                .fetch_add(added, Ordering::Relaxed)
                .saturating_add(added)
                >= 4 * 1024 * 1024
            {
                if stopped
                    .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    let _ = commands.send(HoldCommand::Limit(LimitHit::Bytes));
                }
                return;
            }
            request.append(buffer);
        });
        input.installTapOnBus_bufferSize_format_block(0, 1024, Some(&format), RcBlock::as_ptr(&block));
    }
}

fn cancel_hold(
    engine: &AVAudioEngine,
    request: &SFSpeechAudioBufferRecognitionRequest,
    task: &SFSpeechRecognitionTask,
) {
    unsafe {
        engine.inputNode().removeTapOnBus(0);
        engine.stop();
        request.endAudio();
        task.finish();
        task.cancel();
    }
}

fn finish_hold(
    engine: &AVAudioEngine,
    request: &SFSpeechAudioBufferRecognitionRequest,
    task: &SFSpeechRecognitionTask,
    final_result: &Receiver<()>,
    text: &Mutex<String>,
) -> DictationOutcome {
    unsafe {
        engine.inputNode().removeTapOnBus(0);
        engine.stop();
        request.endAudio();
        task.finish();
    }
    let _ = final_result.recv_timeout(Duration::from_secs(5));
    DictationOutcome::Text(text.lock().unwrap().clone())
}

fn spawn_hold(
    token: VoiceToken,
    on_limit: VoiceDone<LimitHit>,
    receiver: Receiver<HoldCommand>,
    commands: Sender<HoldCommand>,
) {
    autoreleasepool(|_| unsafe {
        let engine = AVAudioEngine::new();
        let recognizer = SFSpeechRecognizer::new();
        let request = SFSpeechAudioBufferRecognitionRequest::new();
        request.setShouldReportPartialResults(true);
        let text = Arc::new(Mutex::new(String::new()));
        let result_text = text.clone();
        let (final_tx, final_rx) = mpsc::channel();
        let handler = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            if let Some(result) = result.as_ref() {
                *result_text.lock().unwrap() = result.bestTranscription().formattedString().to_string();
                if result.isFinal() {
                    let _ = final_tx.send(());
                }
            }
            if !error.is_null() {
                let _ = final_tx.send(());
            }
        });
        let task = recognizer.recognitionTaskWithRequest_resultHandler(&request, &handler);
        let stopped = Arc::new(AtomicUsize::new(0));
        install_tap(&engine, &request, commands.clone(), stopped.clone());
        engine.prepare();
        if engine.startAndReturnError().is_err() {
            stopped.store(3, Ordering::Release);
            cancel_hold(&engine, &request, &task);
            if let Ok(HoldCommand::Finish(done)) = receiver.recv() {
                done(token, DictationOutcome::Refused(VoiceRefusal::Failed));
            }
            return;
        }
        let (timer_stop, timer_rx) = mpsc::channel::<()>();
        let timer_stopped = stopped.clone();
        thread::spawn(move || {
            if timer_rx.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout)
                && timer_stopped
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let _ = commands.send(HoldCommand::Limit(LimitHit::Time));
            }
        });
        let mut on_limit = Some(on_limit);
        let mut limit = None;
        while let Ok(command) = receiver.recv() {
            match command {
                HoldCommand::Limit(hit) => {
                    if limit.is_none() {
                        cancel_hold(&engine, &request, &task);
                        limit = Some(hit);
                        if let Some(done) = on_limit.take() {
                            done(token, hit);
                        }
                    }
                }
                HoldCommand::Finish(done) => {
                    let state = stopped.swap(3, Ordering::AcqRel);
                    let _ = timer_stop.send(());
                    let pending = match state {
                        1 => Some(LimitHit::Time),
                        2 => Some(LimitHit::Bytes),
                        _ => None,
                    };
                    if limit.is_none() && pending.is_some() {
                        cancel_hold(&engine, &request, &task);
                        if let Some(callback) = on_limit.take() {
                            callback(token, pending.unwrap());
                        }
                    }
                    let outcome = if let Some(hit) = limit.or(pending) {
                        DictationOutcome::Limit(hit)
                    } else {
                        finish_hold(&engine, &request, &task, &final_rx, &text)
                    };
                    done(token, outcome);
                    return;
                }
                HoldCommand::Cancel => {
                    stopped.store(3, Ordering::Release);
                    let _ = timer_stop.send(());
                    if limit.is_none() {
                        cancel_hold(&engine, &request, &task);
                    }
                    return;
                }
            }
        }
        stopped.store(3, Ordering::Release);
        let _ = timer_stop.send(());
        if limit.is_none() {
            cancel_hold(&engine, &request, &task);
        }
    });
}

enum Command {
    Speak {
        token: VoiceToken,
        utterances: Vec<String>,
        done: VoiceDone<SpeechEnd>,
    },
    Stop,
}

struct Playback {
    token: VoiceToken,
    remaining: VecDeque<String>,
    done: VoiceDone<SpeechEnd>,
}

/// Uses only voices returned by the system's installed-voice list. Apple does
/// not document where synthesis runs; that list is the basis for availability.
pub(super) struct MacSpeech {
    commands: Sender<Command>,
}

impl MacSpeech {
    pub(super) fn new() -> Option<Self> {
        let voice_id = autoreleasepool(|_| unsafe {
            let voices = AVSpeechSynthesisVoice::speechVoices();
            let language = AVSpeechSynthesisVoice::currentLanguageCode();
            let all = voices.to_vec();
            let languages: Vec<String> = all.iter().map(|v| v.language().to_string()).collect();
            let voice = &all[preferred_voice(&languages, &language.to_string())?];
            Some(voice.identifier().to_string())
        })?;
        let (commands, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("yach-mac-speech".into())
            .spawn(move || speech_worker(receiver, voice_id))
            .ok()?;
        Some(Self { commands })
    }
}

fn preferred_voice(languages: &[String], current: &str) -> Option<usize> {
    languages
        .iter()
        .position(|language| language == current)
        .or_else(|| (!languages.is_empty()).then_some(0))
}

impl VoiceSpeech for MacSpeech {
    fn available(&self) -> bool {
        true
    }

    fn speak(&self, token: VoiceToken, utterances: Vec<String>, done: VoiceDone<SpeechEnd>) {
        if let Err(error) = self.commands.send(Command::Speak {
            token,
            utterances,
            done,
        }) {
            if let Command::Speak { token, done, .. } = error.0 {
                done(token, SpeechEnd::Failed);
            }
        }
    }

    fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }
}

fn speech_worker(receiver: Receiver<Command>, voice_id: String) {
    autoreleasepool(|_| unsafe {
        let synthesizer = AVSpeechSynthesizer::new();
        let Some(voice) = AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(&voice_id)) else {
            for command in receiver {
                if let Command::Speak { token, done, .. } = command {
                    done(token, SpeechEnd::Failed);
                }
            }
            return;
        };
        let mut active: Option<Playback> = None;
        loop {
            let command = if active.is_some() {
                match receiver.recv_timeout(Duration::from_millis(50)) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match receiver.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                }
            };
            if let Some(command) = command {
                if let Some(previous) = active.take() {
                    synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
                    (previous.done)(previous.token, SpeechEnd::Stopped);
                }
                if let Command::Speak {
                    token,
                    utterances,
                    done,
                } = command
                {
                    active = Some(Playback {
                        token,
                        remaining: utterances.into(),
                        done,
                    });
                }
            }
            if !synthesizer.isSpeaking() {
                if let Some(playback) = active.as_mut() {
                    if let Some(text) = playback.remaining.pop_front() {
                        let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
                        utterance.setVoice(Some(&voice));
                        synthesizer.speakUtterance(&utterance);
                    } else if let Some(completed) = active.take() {
                        (completed.done)(completed.token, SpeechEnd::Finished);
                    }
                }
            }
        }
        if let Some(previous) = active {
            synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            (previous.done)(previous.token, SpeechEnd::Stopped);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{MICROPHONE_USAGE, SPEECH_USAGE, preferred_voice, usage_strings_present};

    #[test]
    fn selects_installed_language_or_first_voice() {
        let languages = vec!["en-US".to_owned(), "fr-FR".to_owned()];
        assert_eq!(preferred_voice(&languages, "fr-FR"), Some(1));
        assert_eq!(preferred_voice(&languages, "de-DE"), Some(0));
        assert_eq!(preferred_voice(&[], "en-US"), None);
    }

    #[test]
    fn permission_gate_requires_both_usage_strings() {
        assert!(usage_strings_present(
            |key| key == MICROPHONE_USAGE || key == SPEECH_USAGE
        ));
        assert!(!usage_strings_present(|key| key == MICROPHONE_USAGE));
        assert!(!usage_strings_present(|key| key == SPEECH_USAGE));
    }
}
