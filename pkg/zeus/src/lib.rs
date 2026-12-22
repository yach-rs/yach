//! Yach's desktop interface: the GPUI shell, its feature pages and the desktop settings they read.

pub mod app;
mod application;
mod chat;
mod commands;
mod components;
mod dashboard;
#[expect(
    clippy::disallowed_macros,
    reason = "User-facing text formatting is centralized in the label catalogs"
)]
pub mod labels;
mod onboarding;
mod profile;
mod project;
mod reports;
pub mod settings;
mod terminal;
mod ticket;
pub mod utils;
mod workshop;

pub use application::UserInterfaceInputs;
pub use chat::voice_service::{
    CaptureOutcome, DictationOutcome, LimitHit, PermissionState, SpeechEnd, VoiceCapture, VoiceDictation, VoiceDone,
    VoiceRefusal, VoiceServices, VoiceSpeech, VoiceToken,
};
pub use terminal::headless_terminal_factory;
