//! Yach's mobile interface: its views and their interactivity.

mod chat;
mod chat_actions;
mod chat_builds;
mod chat_pages;
mod chat_pickers;
mod chat_questions;
mod chat_speech;
mod chat_transcript;
mod chat_voice;
mod chat_voice_bind;
mod common;
mod dashboard;
mod file;
mod file_highlight;
mod file_sources;
mod fonts;
mod me;
mod project;
mod project_files;
mod project_sonya;
mod project_terminal;
mod shell;
mod sonya_scope;
mod store;
mod terminal;
mod ticket;
mod workshop;
mod workshop_builds;
mod workshop_commands;
mod workshop_machines;
mod workshop_vaults;

pub use fonts::install_fonts;
pub use me::{MobilePreferences, restore_mobile_preferences};
pub use shell::{
    CaptureOutcome, DictationOutcome, Interaction, LimitHit, NotificationControls, PermissionState, PickFailed,
    PickedImage, Platform, SpeechEnd, VoiceDevice, VoiceEvent, VoiceKind, VoiceRefusal, VoiceToken,
};
pub use slint::{ComponentHandle, PlatformError, SharedString};

slint::include_modules!();

/// The screens shown before the views: startup, pairing and the connection proof.
pub use PairingScreen as Screen;

/// Select a screen without coupling presentation to the mobile lifecycle.
pub fn set_screen(app: &MobileApp, screen: Screen) {
    app.set_screen(screen);
}
