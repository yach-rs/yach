//! Assembly of the desktop's optional voice capabilities.

mod capture;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod speech_linux;
#[cfg(target_os = "windows")]
mod windows;

use std::sync::Arc;

use zeus::VoiceServices;

/// Construct only the capabilities available on this platform.
pub(crate) fn voice_services() -> VoiceServices {
    VoiceServices {
        capture: capture::CpalCapture::new().map(|service| Arc::new(service) as _),
        #[cfg(target_os = "macos")]
        dictation: macos::MacDictation::new().map(|service| Arc::new(service) as _),
        #[cfg(target_os = "windows")]
        dictation: windows::WindowsDictation::new().map(|service| Arc::new(service) as _),
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        dictation: None,
        #[cfg(target_os = "macos")]
        speech: macos::MacSpeech::new().map(|service| Arc::new(service) as _),
        #[cfg(target_os = "linux")]
        speech: speech_linux::SpeechDispatcher::new().map(|service| Arc::new(service) as _),
        #[cfg(target_os = "windows")]
        speech: windows::WindowsSpeech::new().map(|service| Arc::new(service) as _),
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        speech: None,
    }
}
