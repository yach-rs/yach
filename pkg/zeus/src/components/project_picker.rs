//! The one way to assign a library item to projects: a primary **Projects · N** button in the detail footer that
//! opens the Command-style flyup — search, one row per project repository with a toggle, and the key legend.

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
    popover::Popover,
    switch::Switch,
};

use crate::components::Button;
use crate::labels::workshop as labels;

// Phosphor Icons "folder" (regular), Copyright (c) 2023 Phosphor Icons, MIT License.
const FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M216,72H131.31L104,44.69A15.86,15.86,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.4,15.4,0,0,0,39.38,216H216.89A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40ZM216,200H40V88H216Z"/></svg>"#;

/// One project the item can be assigned to; `detail` is the muted state line under its name.
#[derive(Clone, PartialEq)]
pub(crate) struct ProjectChoice {
    pub(crate) id: String,
    pub(crate) name: SharedString,
    pub(crate) on: bool,
    pub(crate) detail: SharedString,
}

/// A row's toggle was flipped; the owner applies it at once.
pub(crate) struct ProjectToggled {
    pub(crate) project: String,
    pub(crate) on: bool,
}

pub(crate) struct ProjectPicker {
    id: SharedString,
    choices: Vec<ProjectChoice>,
    busy: bool,
    open: bool,
    selected: usize,
    query: String,
    search: Entity<InputState>,
    _search: Subscription,
}

impl EventEmitter<ProjectToggled> for ProjectPicker {}

impl ProjectPicker {
    pub(crate) fn new(id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::PROJECTS_SEARCH));
        let subscription = cx.subscribe(
            &search,
            |picker: &mut Self, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    picker.query = state.read(cx).value().trim().to_lowercase();
                    picker.selected = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => picker.toggle_selected(cx),
                _ => {}
            },
        );
        Self {
            id: id.into(),
            choices: Vec::new(),
            busy: false,
            open: false,
            selected: 0,
            query: String::new(),
            search,
            _search: subscription,
        }
    }

    /// The owner restates the rows on every render; only a real change repaints.
    pub(crate) fn set_choices(&mut self, choices: Vec<ProjectChoice>, busy: bool, cx: &mut Context<Self>) {
        if self.choices != choices || self.busy != busy {
            self.choices = choices;
            self.busy = busy;
            cx.notify();
        }
    }

    fn visible(&self) -> Vec<&ProjectChoice> {
        self.choices
            .iter()
            .filter(|choice| choice.name.to_lowercase().contains(&self.query))
            .collect()
    }

    fn toggle(&mut self, project: String, on: bool, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ProjectToggled { project, on });
        }
    }

    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self
            .visible()
            .get(self.selected)
            .map(|choice| (choice.id.clone(), !choice.on))
        else {
            return;
        };
        self.toggle(choice.0, choice.1, cx);
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.visible().len();
        if count == 0 {
            return;
        }
        self.selected = if down {
            (self.selected + 1).min(count - 1)
        } else {
            self.selected.saturating_sub(1)
        };
        cx.notify();
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.selected = 0;
            let focus = self.search.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The footer's primary **Projects · N** button with its flyup. The popover owns the trigger's press and
    /// reports it through `on_open_change`, so the button itself must not toggle on click.
    pub(crate) fn trigger(picker: &Entity<Self>, cx: &App) -> AnyElement {
        let state = picker.read(cx);
        let count = state.choices.iter().filter(|choice| choice.on).count();
        let focus = state.search.read(cx).focus_handle(cx);
        let (close, content) = (picker.downgrade(), picker.downgrade());
        Popover::new(state.id.clone())
            .anchor(Anchor::BottomRight)
            .open(state.open)
            .track_focus(&focus)
            .on_open_change(move |open, window, cx| {
                let _ = close.update(cx, |picker, cx| picker.set_open(*open, window, cx));
            })
            .trigger(
                crate::components::library::footer_size(Button::new("library-projects"))
                    .primary()
                    .icon(Icon::default().data(FOLDER))
                    .label(labels::projects_count(count))
                    .accessibility_label(labels::PROJECTS),
            )
            .content(move |_, _, cx| {
                content
                    .update(cx, |picker, cx| picker.render_flyup(cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .into_any_element()
    }

    fn render_flyup(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, selected_bg, border) = (theme.muted_foreground, theme.selection, theme.border);
        let mut list = div()
            .id("project-picker-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(320.0))
            .overflow_y_scroll();
        let rows: Vec<ProjectChoice> = self.visible().into_iter().cloned().collect();
        for (index, choice) in rows.iter().enumerate() {
            let (project, on) = (choice.id.clone(), choice.on);
            let switch_project = project.clone();
            list = list.child(
                div()
                    .id(("project-picker-row", index))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .when(index == self.selected, |row| row.bg(selected_bg))
                    .hover(|row| row.bg(selected_bg))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .truncate()
                                    .child(choice.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(muted)
                                    .truncate()
                                    .child(choice.detail.clone()),
                            ),
                    )
                    .child(
                        Switch::new(("project-picker-switch", index))
                            .checked(on)
                            .disabled(self.busy)
                            .on_change(cx.listener(move |picker, value: &bool, _, cx| {
                                picker.toggle(switch_project.clone(), *value, cx)
                            })),
                    )
                    .on_click(cx.listener(move |picker, _, _, cx| {
                        picker.selected = index;
                        picker.toggle(project.clone(), !on, cx);
                    })),
            );
        }
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(if self.choices.is_empty() {
                        labels::PROJECTS_NONE
                    } else {
                        labels::LIBRARY_NO_MATCHES
                    }),
            );
        }
        let key = |glyph: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .border_1()
                .border_color(border)
                .rounded(px(2.0))
                .child(glyph)
        };
        let legend = div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(8.0))
            .border_t_1()
            .border_color(border)
            .text_size(px(12.0))
            .text_color(muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(key(Icon::new(IconName::ArrowUp).xsmall().into_any_element()))
                    .child(key(Icon::new(IconName::ArrowDown).xsmall().into_any_element()))
                    .child(labels::PROJECTS_NAVIGATE),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(key(div().child(labels::PROJECTS_KEY_ENTER).into_any_element()))
                    .child(labels::PROJECTS_TOGGLE),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w(px(360.0))
            .capture_action(cx.listener(|picker, _: &MoveUp, _, cx| picker.move_selection(false, cx)))
            .capture_action(cx.listener(|picker, _: &MoveDown, _, cx| picker.move_selection(true, cx)))
            .on_key_down(cx.listener(|picker, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && picker.open {
                    picker.set_open(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                Input::new(&self.search)
                    .focus_bordered(false)
                    .aria_label(labels::PROJECTS_SEARCH)
                    .prefix(Icon::new(IconName::Search).small().text_color(muted))
                    .w_full(),
            )
            .child(list)
            .child(legend)
            .into_any_element()
    }
}
