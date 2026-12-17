//! Yach's mobile interface: its views and their interactivity.

mod chat;
mod chat_actions;
mod chat_pages;
mod chat_pickers;
mod chat_plugins;
mod chat_questions;
mod chat_transcript;
mod common;
mod dashboard;
mod file;
mod file_highlight;
mod fonts;
mod me;
mod project;
mod shell;
mod store;
mod ticket;

pub use fonts::install_fonts;
pub use me::{MobilePreferences, restore_mobile_preferences};
pub use shell::{Interaction, NotificationControls, PickFailed, PickedImage, Platform};
pub use slint::{ComponentHandle, PlatformError, SharedString};

slint::include_modules!();

/// The screens shown before the views: startup, pairing and the connection proof.
pub use PairingScreen as Screen;

/// Select a screen without coupling presentation to the mobile lifecycle.
pub fn set_screen(app: &MobileApp, screen: Screen) {
    app.set_screen(screen);
}
