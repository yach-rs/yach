//! Yach's mobile interface. For now it shows only the application spinner while the app starts.

pub use slint::PlatformError;

slint::include_modules!();

/// Shows the spinner at `fill` (0 to 1) and runs until the window closes.
pub fn run(fill: f32) -> Result<(), slint::PlatformError> {
    let spinner = Spinner::new()?;
    spinner.set_fill(fill);
    spinner.run()
}
