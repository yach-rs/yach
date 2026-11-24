//! The mobile launch. For now it only shows Uranus's spinner; starting the backend comes later.

pub(super) fn main() -> Result<(), uranus::PlatformError> {
    uranus::run(0.0)
}
