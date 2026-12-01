//! Yach's presentational mobile interface.

pub use slint::{ComponentHandle, PlatformError, SharedString};

slint::include_modules!();

/// Screen identifiers accepted by [`set_screen`].
#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Startup = 0,
    Scan = 1,
    ConfirmHost = 2,
    Restart = 3,
    WaitingForHost = 4,
    Proof = 5,
    Failure = 6,
    Celebration = 7,
}

/// Select a screen without coupling presentation to the mobile lifecycle.
pub fn set_screen(app: &MobileApp, screen: Screen) {
    app.set_screen(screen as i32);
}

/// Shows the spinner at `fill` (0 to 1) and runs until the window closes.
pub fn run(fill: f32) -> Result<(), slint::PlatformError> {
    let spinner = Spinner::new()?;
    spinner.set_fill(fill);
    spinner.run()
}
