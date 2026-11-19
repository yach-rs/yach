//! Owns the process's Tokio executor and single Yach instance.

pub(crate) mod adoption;
mod cli;
mod config;
mod credentials;
mod instance;
mod logs;
mod shutdown;
mod tray;

pub(super) use config::{set_notifications, set_peer_connectivity_settings};
pub(super) use instance::DesktopAction;

pub(crate) use adoption::recover_pending_adoption;
pub(crate) use cli::{run_cmd, unlock_daemon};
pub(crate) use config::{
    AppearanceSettings, AssistantColorization, AssistantLineBreaks, AssistantReadingSettings, AssistantTextAlignment,
    AssistantTypography, BindingOverride, ConfigWatches, ContinueSettings, ContinueTarget, KeybindingOverridesSettings,
    LastView, ShellStateSettings, TerminalSettings, Workspace, WorkspaceSwitcherStyle, load_config,
    load_continue_settings, load_last_chat_provider, load_provider_image_dirs, load_terminal_settings,
    register as register_config, save_assistant_reading_settings, save_continue_settings, save_keybinding_changes,
    save_last_chat_provider, save_provider_image_dir, setup_config,
};
pub(crate) use config::{RECORD_RETENTION_SECTION, RecordRetentionSettings, load_record_retention};
pub(crate) use credentials::{
    CredentialDraft, CredentialOwner, CredentialSupplyFailureKind, CredentialSupplyState, MessagingCredentialsError,
};
pub(crate) use instance::{Instance as YachInstance, LaunchKind};
pub(crate) use logs::{LoggingConfig, setup_tracing};
pub(crate) use shutdown::{Shutdown, with_shutdown};
pub(crate) use tray::Tray;

pub use cli::{Cli, Commands, run_version};
