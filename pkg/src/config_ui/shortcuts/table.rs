use gpui::{AnyElement, Context, ElementId, IntoElement, Keystroke, div, prelude::*, px};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, button::ButtonVariants as _};

use crate::application_runtime::Workspace;
use crate::application_ui::{
    BindingSource, EffectiveBinding, EffectiveBindingProvider,
    components::{Button, Input},
    labels::{chat as chat_labels, dashboard as dashboard_labels, shortcuts},
};
use crate::utils::error::YachError;
use crate::utils::host_os::host_os;

use super::editor::load_overrides;
use super::overlay::KeyboardShortcuts;
use super::types::{BindingKey, LoadState};

const COLUMN_WIDTHS: [f32; 5] = [300.0, 180.0, 200.0, 150.0, 120.0];
const COLUMN_GAP: f32 = 12.0;
const TABLE_MIN_WIDTH: f32 = 300.0 + 180.0 + 200.0 + 150.0 + 120.0 + COLUMN_GAP * 4.0 + 16.0;

pub(super) fn search(view: &KeyboardShortcuts) -> impl IntoElement {
    Input::new(&view.search)
        .aria_label(shortcuts::SEARCH_ACTIONS)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .w_full()
        .disabled(view.draft.is_some())
}

pub(super) fn render(view: &KeyboardShortcuts, cx: &mut Context<KeyboardShortcuts>) -> AnyElement {
    match &view.load_state {
        LoadState::Loading => div().flex_1().child(shortcuts::LOADING).into_any_element(),
        LoadState::Failed(error) => load_failure(Some(error), cx),
        LoadState::Unavailable => load_failure(None, cx),
        LoadState::Loaded => render_loaded(view, cx),
    }
}

fn load_failure(error: Option<&YachError>, cx: &mut Context<KeyboardShortcuts>) -> AnyElement {
    let retry = Button::new("shortcuts-load-retry")
        .text()
        .label(shortcuts::RETRY)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .on_click(cx.listener(|this, _, _, cx| load_overrides(this, cx)));
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(12.0))
        .child(if matches!(error, Some(YachError::ConfigServiceUnavailable)) {
            shortcuts::CONFIG_UNAVAILABLE
        } else {
            shortcuts::LOAD_FAILED
        })
        .child(retry)
        .into_any_element()
}

fn render_loaded(view: &KeyboardShortcuts, cx: &mut Context<KeyboardShortcuts>) -> AnyElement {
    let query = view.search.read(cx).value().to_string().to_lowercase();
    let all_bindings = EffectiveBindingProvider::global(cx).bindings();
    let bindings = all_bindings
        .iter()
        .enumerate()
        .filter(|(index, binding)| {
            !all_bindings[..*index]
                .iter()
                .any(|prior| prior.command_id == binding.command_id)
        })
        .map(|(_, binding)| binding)
        .filter(|binding| {
            all_bindings
                .iter()
                .any(|row| row.command_id == binding.command_id && matches_query(row, &query))
        })
        .cloned()
        .collect::<Vec<_>>();

    if bindings.is_empty() {
        return div()
            .flex_1()
            .child(shortcuts::NO_MATCHING_ACTIONS)
            .into_any_element();
    }

    let rows = bindings
        .into_iter()
        .map(|binding| render_row(view, binding, cx).into_any_element())
        .collect::<Vec<_>>();
    let header = render_header(cx).into_any_element();
    div()
        .flex_1()
        .min_h(px(0.0))
        .overflow_scrollbar()
        .child(
            div()
                .min_w(px(TABLE_MIN_WIDTH))
                .flex()
                .flex_col()
                .child(header)
                .children(rows),
        )
        .into_any_element()
}

fn render_header(cx: &Context<KeyboardShortcuts>) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(COLUMN_GAP))
        .px(px(8.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .child(column(shortcuts::ACTION, COLUMN_WIDTHS[0]))
        .child(column(shortcuts::ARGUMENTS, COLUMN_WIDTHS[1]))
        .child(column(shortcuts::KEYSTROKES, COLUMN_WIDTHS[2]))
        .child(column(shortcuts::WORKSPACE, COLUMN_WIDTHS[3]))
        .child(column(shortcuts::SOURCE, COLUMN_WIDTHS[4]))
}

fn render_row(view: &KeyboardShortcuts, binding: EffectiveBinding, cx: &mut Context<KeyboardShortcuts>) -> AnyElement {
    let key = BindingKey {
        command_id: binding.command_id,
        workspace: binding.workspace,
    };
    let selected = view.selected == Some(key);
    let id = row_id(key);
    let keystrokes = binding
        .keystrokes
        .as_deref()
        .map(display_sequence)
        .unwrap_or_else(|| shortcuts::UNBOUND.to_owned());
    let workspaces = EffectiveBindingProvider::global(cx)
        .bindings()
        .iter()
        .filter(|row| row.command_id == binding.command_id)
        .map(|row| row.workspace)
        .collect::<Vec<_>>();
    let workspace = workspace_scope(&workspaces);
    let source = source_label(binding.source);
    let accessible_name = shortcuts::binding_row_accessibility(binding.label, &keystrokes, &workspace, source);
    Button::new(id)
        .ghost()
        .selected(selected)
        .toggled(selected)
        .disabled(view.draft.is_some())
        .accessibility_label(accessible_name)
        .rounded(px(2.0))
        .min_h(px(32.0))
        .w_full()
        .on_click(cx.listener(move |this, _, _, cx| this.select_binding(key, cx)))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(COLUMN_GAP))
                .px(px(8.0))
                .py(px(8.0))
                .w_full()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(column(binding.label, COLUMN_WIDTHS[0]))
                .child(column(shortcuts::NO_ARGUMENTS, COLUMN_WIDTHS[1]))
                .child(column(keystrokes.clone(), COLUMN_WIDTHS[2]))
                .child(column(workspace, COLUMN_WIDTHS[3]))
                .child(column(source, COLUMN_WIDTHS[4])),
        )
        .into_any_element()
}

fn column(value: impl IntoElement + 'static, width: f32) -> impl IntoElement {
    div().w(px(width)).flex_shrink_0().child(value)
}

fn matches_query(binding: &EffectiveBinding, query: &str) -> bool {
    query.is_empty()
        || binding.label.to_lowercase().contains(query)
        || binding
            .keystrokes
            .as_deref()
            .map(display_sequence)
            .unwrap_or_else(|| shortcuts::UNBOUND.to_owned())
            .to_lowercase()
            .contains(query)
        || binding
            .keystrokes
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
            .contains(query)
        || workspace_label(binding.workspace)
            .to_lowercase()
            .contains(query)
        || source_label(binding.source).to_lowercase().contains(query)
        || shortcuts::NO_ARGUMENTS.to_lowercase().contains(query)
}

fn row_id(key: BindingKey) -> ElementId {
    let mut id = key.command_id.to_owned();
    id.push('#');
    id.push_str(match key.workspace {
        Workspace::Global => "global",
        Workspace::Dashboard => "delivery",
        Workspace::Chat => "chat",
        Workspace::Project => "project",
        Workspace::Ticket => "ticket",
    });
    ElementId::Name(id.into())
}

pub(super) fn display_sequence(sequence: &str) -> String {
    let display = sequence
        .split_whitespace()
        .filter_map(|stroke| Keystroke::parse_with_os(stroke, host_os()).ok())
        .map(|stroke| stroke.display(host_os()).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    if display.is_empty() {
        sequence.to_owned()
    } else {
        display
    }
}

pub(super) fn workspace_label(workspace: Workspace) -> &'static str {
    match workspace {
        Workspace::Global => shortcuts::GLOBAL,
        Workspace::Dashboard => dashboard_labels::WORKSPACE_DASHBOARD,
        Workspace::Chat => chat_labels::WORKSPACE_CHAT,
        Workspace::Project => shortcuts::WORKSPACE_PROJECT,
        Workspace::Ticket => shortcuts::WORKSPACE_TICKET,
    }
}

pub(super) fn workspace_scope(workspaces: &[Workspace]) -> String {
    let labels = workspaces
        .iter()
        .map(|workspace| workspace_label(*workspace))
        .collect::<Vec<_>>();
    shortcuts::workspace_scope(&labels)
}

pub(super) fn source_label(source: BindingSource) -> &'static str {
    match source {
        BindingSource::Default => shortcuts::DEFAULT_SOURCE,
        BindingSource::SavedOverride => shortcuts::USER_SOURCE,
    }
}
