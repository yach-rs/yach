//! Reuse Kit controls directly; add Yach compositions only for demonstrated shared behavior.

mod app_spinner;
mod provider_mark;

pub(crate) use app_spinner::{AppSpinner, YACH_MARK};

pub(crate) use gpui_kit::component::Icon;
pub(crate) use gpui_kit::component::WindowExt;
pub(crate) use gpui_kit::component::button::Button;
pub(crate) use gpui_kit::component::input::{Input, InputEvent, InputState};
pub(crate) use provider_mark::{ProviderIcon, ProviderMark};
