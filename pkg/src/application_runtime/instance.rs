use std::path::Path;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::Instance;
#[cfg(target_os = "macos")]
pub(crate) use macos::Instance;
#[cfg(target_os = "windows")]
pub(crate) use windows::Instance;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DesktopAction {
    Open,
    ToggleNotifications,
    ToggleDiscussServer,
    TogglePeerConnectivity,
    Quit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LaunchKind {
    Window,
    Daemon,
    Command,
}

#[expect(
    clippy::disallowed_macros,
    reason = "The single-instance identity is a stable machine identifier"
)]
fn instance_name(data_dir: &Path) -> String {
    let identity = blake3::hash(data_dir.as_os_str().as_encoded_bytes());
    format!("app.yach.Instance.p{identity}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::instance_name;

    #[test]
    fn same_configuration_has_a_stable_instance_name() {
        assert_eq!(
            instance_name(Path::new("/profiles/one")),
            instance_name(Path::new("/profiles/one"))
        );
    }

    #[test]
    fn separate_configurations_have_separate_instance_names() {
        assert_ne!(
            instance_name(Path::new("/profiles/one")),
            instance_name(Path::new("/profiles/two"))
        );
    }
}
