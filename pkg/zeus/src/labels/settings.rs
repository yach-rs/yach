pub(crate) const TITLE: &str = "Settings";
pub(crate) const CLOSE_WITH_ESCAPE: &str = "Close · Esc";
pub(crate) const DESKTOP: &str = "Desktop";
pub(crate) const FLOW: &str = "Tickets";
pub(crate) const APPEARANCE: &str = "Appearance";
pub(crate) const TYPOGRAPHY_CUSTOM: &str = "Custom";
pub(crate) const TYPOGRAPHY_HEADER_FONT: &str = "Header font";
pub(crate) const TYPOGRAPHY_BODY_FONT: &str = "Body font";
pub(crate) const TYPOGRAPHY_CODE_FONT: &str = "Code font";
pub(crate) const DISCUSS: &str = "Chat";
pub(crate) const TERMINAL_TITLE: &str = "Terminal";
pub(crate) const TERMINAL_SHOW_STATUS_BAR: &str = "Show status bar";
pub(crate) const TERMINAL_SHOW_STATUS_BAR_HINT: &str = "Show the status bar while Terminal is open.";
pub(crate) const TERMINAL_ALLOW_MENU: &str = "Show the app row";
pub(crate) const TERMINAL_ALLOW_MENU_HINT: &str = "Show the app row, with the menu and workspace switcher, above Terminal. Without it, Alt+1 to Alt+6 still switch workspaces.";
pub(crate) const TERMINAL_ALLOW_MY_DAY: &str = "Allow My Day flyover";
pub(crate) const TERMINAL_ALLOW_MY_DAY_HINT: &str = "Allow My Day over Terminal.";
pub(crate) const TERMINAL_SHELL_LABEL: &str = "Shell interpreter";
pub(crate) const TERMINAL_SHELL_HINT: &str = "Leave empty to use your default shell.";
pub(crate) const TERMINAL_INITIAL_COMMAND_LABEL: &str = "Initial command";
pub(crate) const TERMINAL_INITIAL_COMMAND_HINT: &str = "Optional; runs inside the shell when Terminal starts.";
pub(crate) const TERMINAL_RESTART_NOTE: &str = "Shell and initial command changes apply the next time Terminal starts.";
pub(crate) const TERMINAL_FONT_FAMILY: &str = "Font family";
pub(crate) const TERMINAL_FONT_DEFAULT: &str = "Use application monospace font";
pub(crate) const TERMINAL_FONT_SIZE: &str = "Font size";
pub(crate) const TERMINAL_FONT_SIZE_HINT: &str = "In pixels. Leave empty to use the application font size.";
pub(crate) const TERMINAL_FONT_SIZE_INVALID: &str =
    "Enter a whole number from 1 to 256, or leave blank to use the application font size.";
pub(crate) const TERMINAL_CONFIG_LOADING: &str = "Loading Terminal settings…";
pub(crate) const TERMINAL_CONFIG_LOAD_FAILED: &str = "Terminal settings could not be loaded.";
pub(crate) const ACCOUNTS: &str = "Accounts";
pub(crate) const NOTIFICATIONS_SAVE_FAILED: &str =
    "Desktop notifications could not be saved. The saved setting was restored.";
pub(crate) const COMPLETED_RUN_RETENTION: &str = "Routines retention";
pub(crate) const COMPLETED_RUN_RETENTION_UNIT: &str = "completed runs";
pub(crate) const FLOW_CONFIG_LOADING: &str = "Loading Tickets settings…";
pub(crate) const FLOW_CONFIG_LOAD_FAILED: &str = "Tickets settings could not be loaded.";
pub(crate) const FLOW_RETENTION_INVALID: &str = "Enter a whole number from 0 to 4,294,967,295.";
pub(crate) const FLOW_RETENTION_APPLY_PENDING: &str = "Waiting for Flow to confirm the applied value…";
pub(crate) const DISCARDED_RECORD_RETENTION: &str = "Discarded-record retention";
pub(crate) const DISCARDED_RECORD_RETENTION_UNIT: &str = "days";
pub(crate) const RECORD_RETENTION_LOADING: &str = "Loading discarded-record retention…";
pub(crate) const RECORD_RETENTION_LOAD_FAILED: &str = "Discarded-record retention could not be loaded.";
pub(crate) const RECORD_RETENTION_INVALID: &str = "Enter a whole number from 0 to 4,294,967,295.";
pub(crate) const EXECUTION_FOLDER: &str = "Flow workspaces folder";
pub(crate) const EXECUTION_FOLDER_HINT: &str =
    "Where Yach creates dedicated flow workspaces. Changes apply after restart; running flows keep their folder.";
pub(crate) const EXECUTION_FOLDER_CHOOSE: &str = "Choose folder";
pub(crate) const EXECUTION_FOLDER_DEFAULT: &str = "Use default";
pub(crate) const BUILD_LOG_FOLDER: &str = "Build logs folder";
pub(crate) const BUILD_LOG_HINT: &str = "Choose a project to set where its build logs are stored.";
pub(crate) const BUILD_LOG_PROJECT: &str = "Choose project";
pub(crate) const BUILD_LOG_SAVE: &str = "Save";
pub(crate) const BUILD_LOG_SAVED: &str = "Build logs folder saved.";
pub(crate) const BUILD_LOG_SAVE_FAILED: &str = "Could not save the build logs folder.";
pub(crate) const EXECUTION_FOLDER_LOADING: &str = "Loading the phase workspaces folder…";
pub(crate) const EXECUTION_FOLDER_LOAD_FAILED: &str = "The phase workspaces folder could not be loaded.";
pub(crate) const EXECUTION_FOLDER_RELATIVE: &str = "Enter an absolute folder path.";
pub(crate) const EXECUTION_FOLDER_SAVED: &str = "Saved. Restart Yach to use this folder.";
pub(crate) const COLOR_THEME: &str = "Color theme";
pub(crate) const TYPOGRAPHY: &str = "Typography";
pub(crate) const THEME_KIT_DARK: &str = "Kit Dark";
pub(crate) const THEME_KIT_LIGHT: &str = "Kit Light";
pub(crate) const THEME_TOKYO_NIGHT: &str = "Tokyo Night";
pub(crate) const THEME_CATPPUCCIN_MOCHA: &str = "Catppuccin Mocha";
pub(crate) const THEME_NORD: &str = "Nord";
pub(crate) const THEME_DRACULA: &str = "Dracula";
pub(crate) const THEME_GRUVBOX_DARK: &str = "Gruvbox Dark";
pub(crate) const THEME_ONE_DARK: &str = "One Dark";
pub(crate) const THEME_GITHUB_LIGHT: &str = "GitHub Light";
pub(crate) const THEME_SOLARIZED_LIGHT: &str = "Solarized Light";
pub(crate) const TYPOGRAPHY_DEFAULT: &str = "Literata — Geist + Geist Mono";
pub(crate) const TYPOGRAPHY_READABLE: &str = "Default — Lora + Nunito + Source Code Pro";
pub(crate) const TYPOGRAPHY_GEIST: &str = "Geist — Geist Mono";
pub(crate) const TYPOGRAPHY_WARM: &str = "Warm — Merriweather + Roboto + Source Code Pro";
pub(crate) const TYPOGRAPHY_TECHNICAL: &str = "Technical — Prompt + Source Serif 4 + Fira Code";
pub(crate) const TYPOGRAPHY_PREVIEW_HEADING: &str = "Review a change";
pub(crate) const TYPOGRAPHY_PREVIEW_BODY: &str = "The checks passed. Open the ticket to review the change.";
pub(crate) const TYPOGRAPHY_PREVIEW_CODE: &str = "ticket::review";
pub(crate) const TYPOGRAPHY_SAVED: &str = "Typography saved. Applies throughout Yach.";
pub(crate) const THEME_SAVED: &str = "Color theme saved. Applies throughout Yach.";
pub(crate) const THEME_SAVE_FAILED: &str =
    "Color theme could not be saved. Your previous saved theme has been restored.";
pub(crate) const THEME_UNAVAILABLE: &str =
    "The saved color theme could not be applied. The active theme remains in use; choose another.";
pub(crate) const TYPOGRAPHY_SAVE_FAILED: &str =
    "Typography could not be saved. Your previous saved pairing has been restored.";
pub(crate) const TYPOGRAPHY_UNAVAILABLE: &str =
    "The saved type pairing could not be applied. The active pairing remains in use; choose another.";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const PENDING: &str = "Saving…";
pub(crate) const SAVED: &str = "Saved.";

pub(crate) fn flow_owner_update_failed(error: &str) -> String {
    format!("Saved in Config, but Flow did not apply the completed-run retention change: {error}")
}

pub(crate) fn flow_retention_save_failed(error: &str) -> String {
    format!("Routines retention could not be saved: {error}")
}

pub(crate) fn record_retention_save_failed(error: &str) -> String {
    format!("Discarded-record retention could not be saved: {error}")
}

pub(crate) fn execution_folder_save_failed(error: &str) -> String {
    format!("The phase workspaces folder could not be saved: {error}")
}

pub(crate) fn unavailable_fonts(families: &[&str]) -> String {
    format!(
        "These font families are unavailable: {}. Choose another type pairing.",
        families.join(", ")
    )
}
