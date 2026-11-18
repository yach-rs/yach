use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Subscription, Window, div, px, rems};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{Mutex, watch},
};

use aves::bus::BusRpcContext;

use crate::application_runtime::{AppearanceSettings, WorkspaceSwitcherStyle};
use crate::application_ui::components::Button;
use crate::application_ui::{
    THEME_CHOICES, TYPOGRAPHY_PAIRINGS, TypographyPairing, active_theme_choice, active_typography, available_families,
    labels::settings as labels, missing_families,
};
use crate::config_ui::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, save_section,
};

use super::types::{Area, AreaView};

type ChoiceState = SelectState<SearchableVec<&'static str>>;

pub(super) const AREA: Area = Area::Appearance;

const SECTION: &str = "appearance";

#[derive(Clone, Copy, PartialEq)]
enum EditedPreference {
    Theme,
    Typography,
    Switcher,
}

struct AppearanceArea {
    edits: Arc<LiveEditController<AppearanceSettings>>,
    state: watch::Receiver<EditSnapshot<AppearanceSettings>>,
    theme_select: Option<Entity<ChoiceState>>,
    typography_select: Option<Entity<ChoiceState>>,
    _theme_subscription: Option<Subscription>,
    _typography_subscription: Option<Subscription>,
    unavailable: Option<(String, Vec<&'static str>)>,
    unavailable_attempted: bool,
    theme_unavailable: bool,
    last_edited: EditedPreference,
    selection_recovered: bool,
}

impl AppearanceArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        mut appearance: watch::Receiver<AppearanceSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = appearance.borrow_and_update().clone();
        let current = Arc::new(Mutex::new(initial.clone()));
        let save_context = context.clone();
        let save_current = Arc::clone(&current);
        let edits = Arc::new(LiveEditController::new(
            runtime,
            initial,
            CommitTrigger::Change,
            ApplyBehavior::Live,
            move |next| {
                let context = save_context.clone();
                let current = Arc::clone(&save_current);
                Box::pin(async move {
                    let mut saved = current.lock().await;
                    save_section(context, SECTION, next.clone()).await?;
                    *saved = next;
                    Ok(())
                })
            },
        ));
        let state = edits.subscribe();
        let external_edits = Arc::clone(&edits);
        let external_current = Arc::clone(&current);
        cx.spawn(async move |weak, app| {
            while appearance.changed().await.is_ok() {
                let value = appearance.borrow_and_update().clone();
                *external_current.lock().await = value.clone();
                external_edits.external_update(value);
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();

        let state_updates = edits.subscribe();
        cx.spawn(async move |weak, app| {
            let mut state_updates = state_updates;
            while state_updates.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();

        Self {
            edits,
            state,
            theme_select: None,
            typography_select: None,
            _theme_subscription: None,
            _typography_subscription: None,
            unavailable: None,
            unavailable_attempted: false,
            theme_unavailable: false,
            last_edited: EditedPreference::Theme,
            selection_recovered: false,
        }
    }

    fn ensure_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_select.is_none() {
            let state = cx.new(|cx| {
                ChoiceState::new(
                    SearchableVec::new(THEME_CHOICES.map(|choice| choice.label).to_vec()),
                    None,
                    window,
                    cx,
                )
            });
            let requested = self.state.borrow().persisted.selected_theme.clone();
            let active = active_theme_choice(cx);
            self.theme_unavailable = active.is_none_or(|choice| choice.id != requested);
            let selected_label = active
                .map(|choice| choice.label)
                .unwrap_or(THEME_CHOICES[0].label);
            state.update(cx, |state, cx| state.set_selected_value(&selected_label, window, cx));
            self._theme_subscription = Some(cx.subscribe(&state, |this, _, event: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    if let Some(choice) = THEME_CHOICES.iter().find(|choice| choice.label == *id) {
                        let snapshot = this.state.borrow();
                        let mut next = snapshot
                            .attempted
                            .as_ref()
                            .unwrap_or(&snapshot.persisted)
                            .clone();
                        next.selected_theme = choice.id.to_owned();
                        this.last_edited = EditedPreference::Theme;
                        this.theme_unavailable = false;
                        this.selection_recovered = false;
                        this.edits.on_change(next);
                    }
                    cx.notify();
                }
            }));
            self.theme_select = Some(state);
        }

        if self.typography_select.is_none() {
            let state = cx.new(|cx| {
                ChoiceState::new(
                    SearchableVec::new(TYPOGRAPHY_PAIRINGS.map(|pairing| pairing.label).to_vec()),
                    None,
                    window,
                    cx,
                )
            });
            let requested = self.state.borrow().persisted.selected_typography.clone();
            let active = active_typography(cx);
            if active.is_none_or(|pairing| pairing.id != requested) {
                let missing = typography_pairing(&requested)
                    .map(|pairing| missing_families(pairing, &available_families(cx)))
                    .unwrap_or_default();
                self.unavailable = Some((requested, missing));
            }
            let selected_label = active
                .map(|pairing| pairing.label)
                .unwrap_or(TYPOGRAPHY_PAIRINGS[0].label);
            state.update(cx, |state, cx| state.set_selected_value(&selected_label, window, cx));
            self._typography_subscription = Some(cx.subscribe(&state, |this, _, event: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    let Some(pairing) = TYPOGRAPHY_PAIRINGS
                        .iter()
                        .find(|pairing| pairing.label == *id)
                    else {
                        return;
                    };
                    let missing = missing_families(pairing, &available_families(cx));
                    if !missing.is_empty() {
                        this.unavailable = Some((pairing.label.to_owned(), missing));
                        this.unavailable_attempted = true;
                    } else {
                        this.unavailable = None;
                        this.unavailable_attempted = false;
                        let snapshot = this.state.borrow();
                        let mut next = snapshot
                            .attempted
                            .as_ref()
                            .unwrap_or(&snapshot.persisted)
                            .clone();
                        next.selected_typography = pairing.id.to_owned();
                        this.last_edited = EditedPreference::Typography;
                        this.selection_recovered = false;
                        this.edits.on_change(next);
                    }
                    cx.notify();
                }
            }));
            self.typography_select = Some(state);
        }
    }

    fn feedback(
        &self,
        snapshot: &EditSnapshot<AppearanceSettings>,
        preference: EditedPreference,
    ) -> (Option<String>, bool) {
        if preference == EditedPreference::Theme && self.theme_unavailable {
            return (Some(labels::THEME_UNAVAILABLE.to_owned()), false);
        }
        if preference == EditedPreference::Typography
            && let Some((_, missing)) = &self.unavailable
        {
            let message = if missing.is_empty() {
                labels::TYPOGRAPHY_UNAVAILABLE.to_owned()
            } else {
                labels::unavailable_fonts(missing)
            };
            return (Some(message), false);
        }
        let (saved, failed) = match preference {
            EditedPreference::Theme => (labels::THEME_SAVED, labels::THEME_SAVE_FAILED),
            EditedPreference::Typography => (labels::TYPOGRAPHY_SAVED, labels::TYPOGRAPHY_SAVE_FAILED),
            EditedPreference::Switcher => (labels::SWITCHER_SAVED, labels::SWITCHER_SAVE_FAILED),
        };
        match snapshot.feedback {
            EditFeedback::Pending if self.last_edited == preference => (Some(labels::PENDING.to_owned()), false),
            EditFeedback::AppliedLive if self.last_edited == preference => (Some(saved.to_owned()), false),
            EditFeedback::Failed if self.last_edited == preference => (Some(failed.to_owned()), true),
            _ => (None, false),
        }
    }

    /// Two-part Compact | Comfortable toggle; the chosen part fills.
    fn switcher_toggle(&self, current: WorkspaceSwitcherStyle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut toggle = div().w(px(260.0)).flex().flex_row().gap(px(2.0));
        for (id, label, style) in [
            (
                "settings-switcher-compact",
                labels::SWITCHER_COMPACT,
                WorkspaceSwitcherStyle::Compact,
            ),
            (
                "settings-switcher-comfortable",
                labels::SWITCHER_COMFORTABLE,
                WorkspaceSwitcherStyle::Comfortable,
            ),
        ] {
            let button = Button::new(id)
                .label(label)
                .rounded(px(2.0))
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let snapshot = this.state.borrow();
                    let mut next = snapshot
                        .attempted
                        .as_ref()
                        .unwrap_or(&snapshot.persisted)
                        .clone();
                    drop(snapshot);
                    if next.workspace_switcher == style {
                        return;
                    }
                    next.workspace_switcher = style;
                    this.last_edited = EditedPreference::Switcher;
                    this.edits.on_change(next);
                    cx.notify();
                }));
            toggle = toggle.child(if current == style {
                button.primary()
            } else {
                button.outline()
            });
        }
        toggle
    }

    fn preference_row(
        &self,
        label: &'static str,
        select: impl IntoElement,
        feedback: Option<String>,
        retry: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(label)
                    .child(select),
            )
            .when_some(feedback, |row, text| {
                let message = div()
                    .text_size(rems(0.875))
                    .text_color(cx.theme().muted_foreground)
                    .child(text);
                row.child(if retry {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(message)
                        .child(
                            Button::new("settings-appearance-retry")
                                .text()
                                .label(labels::RETRY)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.edits.retry();
                                    cx.notify();
                                })),
                        )
                } else {
                    message
                })
            })
    }
}

impl Render for AppearanceArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_selects(window, cx);
        let snapshot = self.state.borrow().clone();
        let displayed = snapshot.attempted.as_ref().unwrap_or(&snapshot.persisted);
        if !matches!(snapshot.feedback, EditFeedback::Pending | EditFeedback::Failed) {
            self.theme_unavailable = active_theme_choice(cx).is_none_or(|active| active.id != displayed.selected_theme);
            if !self.unavailable_attempted
                && active_typography(cx).is_none_or(|active| active.id != displayed.selected_typography)
            {
                let missing = typography_pairing(&displayed.selected_typography)
                    .map(|pairing| missing_families(pairing, &available_families(cx)))
                    .unwrap_or_default();
                self.unavailable = Some((displayed.selected_typography.clone(), missing));
            } else if !self.unavailable_attempted {
                self.unavailable = None;
            }
        }
        let (theme_feedback, theme_retry) = self.feedback(&snapshot, EditedPreference::Theme);
        let (typography_feedback, typography_retry) = self.feedback(&snapshot, EditedPreference::Typography);
        let (Some(theme_select), Some(typography_select)) =
            (self.theme_select.as_ref(), self.typography_select.as_ref())
        else {
            return div().w_full();
        };
        let typography_value = if self.unavailable.is_some() || snapshot.feedback == EditFeedback::Failed {
            active_typography(cx)
                .map(|pairing| pairing.id)
                .unwrap_or("default")
                .to_owned()
        } else {
            displayed.selected_typography.clone()
        };
        let recover_selection =
            snapshot.feedback == EditFeedback::Failed || self.unavailable.is_some() || self.theme_unavailable;
        if recover_selection && !self.selection_recovered {
            let theme_label = if self.theme_unavailable {
                active_theme_choice(cx)
                    .map(|choice| choice.label)
                    .unwrap_or(THEME_CHOICES[0].label)
            } else {
                THEME_CHOICES
                    .iter()
                    .find(|choice| choice.id == snapshot.persisted.selected_theme)
                    .map(|choice| choice.label)
                    .unwrap_or(THEME_CHOICES[0].label)
            };
            theme_select.update(cx, |state, cx| state.set_selected_value(&theme_label, window, cx));
            let typography_label = if self.unavailable.is_some() {
                active_typography(cx)
                    .map(|pairing| pairing.label)
                    .unwrap_or(TYPOGRAPHY_PAIRINGS[0].label)
            } else {
                typography_pairing(&snapshot.persisted.selected_typography)
                    .map(|pairing| pairing.label)
                    .unwrap_or(TYPOGRAPHY_PAIRINGS[0].label)
            };
            typography_select.update(cx, |state, cx| state.set_selected_value(&typography_label, window, cx));
            self.selection_recovered = true;
        } else if self.selection_recovered {
            if let Some(choice) = active_theme_choice(cx)
                && choice.id == displayed.selected_theme
            {
                theme_select.update(cx, |state, cx| state.set_selected_value(&choice.label, window, cx));
            }
            if let Some(pairing) = active_typography(cx)
                && pairing.id == displayed.selected_typography
            {
                typography_select.update(cx, |state, cx| state.set_selected_value(&pairing.label, window, cx));
            }
            self.selection_recovered = false;
        }
        let preview = typography_pairing(&typography_value);
        let (switcher_feedback, switcher_retry) = self.feedback(&snapshot, EditedPreference::Switcher);
        let switcher = self.switcher_toggle(displayed.workspace_switcher, cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(
                self.preference_row(
                    labels::COLOR_THEME,
                    // Kit Select uses its default dropdown popover surface; its public builder
                    // refines only the trigger, so this does not claim a shadow override.
                    Select::new(theme_select)
                        .id("settings-appearance-theme")
                        .accessibility_label(labels::COLOR_THEME)
                        .min_h(px(32.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().muted)
                        .border_1()
                        .border_color(cx.theme().border)
                        .w(px(260.0)),
                    theme_feedback,
                    theme_retry,
                    cx,
                ),
            )
            .child(
                self.preference_row(
                    labels::TYPOGRAPHY,
                    Select::new(typography_select)
                        .id("settings-appearance-typography")
                        .accessibility_label(labels::TYPOGRAPHY)
                        .min_h(px(32.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().muted)
                        .border_1()
                        .border_color(cx.theme().border)
                        .w(px(260.0)),
                    typography_feedback,
                    typography_retry,
                    cx,
                ),
            )
            .child(self.preference_row(
                labels::WORKSPACE_SWITCHER,
                switcher,
                switcher_feedback,
                switcher_retry,
                cx,
            ))
            .when_some(preview, |area, pairing| {
                area.child(crate::application_ui::pairing_preview(
                    cx,
                    pairing,
                    labels::TYPOGRAPHY_PREVIEW_HEADING,
                    labels::TYPOGRAPHY_PREVIEW_BODY,
                ))
            })
    }
}

/// Builds the area from the registered appearance watch and the existing Config bus.
///
/// The Settings composition site supplies its Tokio handle, typed Config request context,
/// and `ConfigWatches::appearance.clone()`; it need not own appearance edit state.
pub(super) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    appearance: watch::Receiver<AppearanceSettings>,
) -> AreaView {
    cx.new(|cx| AppearanceArea::new(runtime, context, appearance, cx))
        .into()
}

fn typography_pairing(id: &str) -> Option<&'static TypographyPairing> {
    TYPOGRAPHY_PAIRINGS.iter().find(|pairing| pairing.id == id)
}
