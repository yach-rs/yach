//! Yach's executable: the entry point and the desktop and mobile launches.

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;

#[cfg(any(target_os = "android", target_os = "ios"))]
mod mobile;

// The backend's modules, reached as `crate::<domain>` throughout the executable.
use hades::{enclave, project, ticket};

#[cfg(feature = "qa")]
use hades::{tasks, user, workshop};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hades::utils::error::YachError;

#[cfg(any(target_os = "android", target_os = "ios"))]
use uranus::PlatformError;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn main() -> Result<(), YachError> {
    desktop::main()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn main() -> Result<(), PlatformError> {
    mobile::main()
}
