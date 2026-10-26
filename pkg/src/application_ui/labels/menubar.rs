use gpui::Keystroke;

use crate::utils::host_os::host_os;

pub(crate) const FILE: &str = "File";
pub(crate) const VIEW: &str = "View";
pub(crate) const TOOLS: &str = "Tools";
pub(crate) const NO_MATCHING_COMMANDS: &str = "No matching commands";
pub(crate) const SECTION_PREFERENCES: &str = "Preferences";
pub(crate) const SECTION_SHORTCUTS: &str = "Shortcuts";
pub(crate) const SECTION_COMMANDS: &str = "Commands";

pub(crate) fn bird_menu_accessible_name(application: &str) -> String {
    format!("Open {application} menu")
}

pub(crate) fn filter_category(category: &str) -> String {
    format!("Filter all {category} commands...")
}

pub(crate) fn command_accessible_name(label: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(shortcut) => format!("{label}, keyboard shortcut {shortcut}"),
        None => label.to_owned(),
    }
}

pub(crate) fn format_keystrokes(sequence: &str) -> Option<String> {
    sequence.split_whitespace().next()?;
    let keystrokes = sequence
        .split_whitespace()
        .map(|stroke| Keystroke::parse_with_os(stroke, host_os()))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some(
        keystrokes
            .iter()
            .map(|stroke| stroke.display(host_os()).to_string())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod test {
    use super::{command_accessible_name, format_keystrokes};

    #[test]
    fn accessible_command_name_includes_effective_shortcut() {
        assert_eq!(
            command_accessible_name("Preferences", Some("Ctrl+,")),
            "Preferences, keyboard shortcut Ctrl+,"
        );
    }

    #[test]
    fn formats_modified_keystroke_for_native_display() {
        let formatted = format_keystrokes("ctrl-,");
        assert!(formatted.is_some_and(|value| !value.contains("secondary-")));
    }
}
