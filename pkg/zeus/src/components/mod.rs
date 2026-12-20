//! Shared pieces every page builds from. Reuse Kit controls directly; add a Yach composition here once two
//! pages need it.

pub(crate) mod allowance;
mod app_spinner;
mod back_button;
mod bill_art;
pub(crate) mod build_target_chooser;
pub(crate) mod caret_tree;
pub(crate) mod diagram_layout;
pub(crate) mod file_reader;
pub(crate) mod file_viewer;
pub(crate) mod frame;
pub(crate) mod front_matter;
pub(crate) mod fullscreen;
pub(crate) mod layout;
pub(crate) mod library;
pub(crate) mod machine_row;
pub(crate) mod markdown;
pub(crate) mod marks;
pub(crate) mod masthead;
mod mermaid;
pub(crate) mod model_menu;
pub(crate) mod moment;
pub(crate) mod placement_chooser;
pub(crate) mod project_picker;
pub(crate) mod project_store;
mod provider_mark;
mod qr_code;
pub(crate) mod rail;
pub(crate) mod reading_settings;
pub(crate) mod reviews;
pub(crate) mod reviews_rail;
mod rotation;
pub(crate) mod sonya_bar;
pub(crate) mod task_order;
pub(crate) mod task_workbooks;
pub(crate) mod ticket_link_row;
pub(crate) mod ticket_row;
pub(crate) mod vault_search;
pub(crate) mod workbook_editor;
pub(crate) mod workbook_gallery;

pub(crate) use app_spinner::{AppSpinner, YACH_MARK};
pub(crate) use back_button::{Destination, nav_button};
pub(crate) use bill_art::{BILL_SCENES, bill_art_path};

pub(crate) use gpui_kit::component::Icon;
pub(crate) use gpui_kit::component::WindowExt;
pub(crate) use gpui_kit::component::button::Button;
pub(crate) use gpui_kit::component::input::{Input, InputEvent, InputState};
pub(crate) use provider_mark::{ProviderIcon, ProviderMark};
pub(crate) use qr_code::qr_code;
pub(crate) use rotation::{RotationChanged, RotationDecisions};
