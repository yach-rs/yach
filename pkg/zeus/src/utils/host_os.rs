use gpui::OperatingSystem;

/// Returns the operating system used for native keyboard notation.
pub(crate) fn host_os() -> OperatingSystem {
    #[cfg(target_os = "macos")]
    return OperatingSystem::Mac;
    #[cfg(target_os = "windows")]
    return OperatingSystem::Windows;
    #[cfg(target_os = "linux")]
    return OperatingSystem::Linux;
    #[cfg(target_os = "freebsd")]
    return OperatingSystem::FreeBsd;
    #[allow(unreachable_code)]
    OperatingSystem::Unknown
}
