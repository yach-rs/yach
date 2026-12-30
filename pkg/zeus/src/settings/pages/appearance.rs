use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, IntoElement, Render, Subscription, Window, div, px};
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

use crate::application::theme::apply_theme;
use crate::application::{
    THEME_CHOICES, TYPOGRAPHY_PAIRINGS, TypographyPairing, active_theme_choice, active_typography, available_families,
    missing_families,
};
use crate::components::Button;
use crate::labels::settings as labels;
use crate::settings::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, save_section,
};
use crate::settings::store::{AppearanceSettings, CustomTypography};

use super::types::{Area, AreaView, hint, preference_row as aligned_row};

const CONTROL_WIDTH: f32 = 360.0;

type ChoiceState = SelectState<SearchableVec<&'static str>>;
type FontState = SelectState<SearchableVec<String>>;

const FONT_ROLES: [(&str, &str); 3] = [
    ("settings-appearance-header-font", labels::TYPOGRAPHY_HEADER_FONT),
    ("settings-appearance-body-font", labels::TYPOGRAPHY_BODY_FONT),
    ("settings-appearance-code-font", labels::TYPOGRAPHY_CODE_FONT),
];

struct FontPicker {
    select: Entity<FontState>,
    displayed: String,
    _subscription: Subscription,
}

pub(super) const AREA: Area = Area::Appearance;

const SECTION: &str = "appearance";

#[derive(Clone, Copy, PartialEq)]
enum EditedPreference {
    Theme,
    Typography,
}

struct AppearanceArea {
    edits: Arc<LiveEditController<AppearanceSettings>>,
    state: watch::Receiver<EditSnapshot<AppearanceSettings>>,
    theme_select: Option<Entity<ChoiceState>>,
    typography_select: Option<Entity<ChoiceState>>,
    displayed_typography_label: &'static str,
    font_pickers: Option<[FontPicker; 3]>,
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
                let snapshot = state_updates.borrow_and_update().clone();
                let _ = weak.update(app, |view, cx| {
                    let target = match snapshot.feedback {
                        EditFeedback::Pending => snapshot.attempted.as_ref().unwrap_or(&snapshot.persisted),
                        _ => &snapshot.persisted,
                    };
                    view.theme_unavailable = !apply_theme(cx, &target.selected_theme);
                    cx.notify();
                });
            }
        })
        .detach();

        Self {
            edits,
            state,
            theme_select: None,
            typography_select: None,
            displayed_typography_label: TYPOGRAPHY_PAIRINGS[0].label,
            font_pickers: None,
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
                    SearchableVec::new(
                        TYPOGRAPHY_PAIRINGS
                            .iter()
                            .map(|pairing| pairing.label)
                            .chain([labels::TYPOGRAPHY_CUSTOM])
                            .collect::<Vec<_>>(),
                    ),
                    None,
                    window,
                    cx,
                )
            });
            let requested = self.state.borrow().persisted.selected_typography.clone();
            let active = active_typography(cx);
            if active != Some(requested.as_str()) {
                let missing = typography_pairing(&requested)
                    .map(|pairing| missing_families(pairing, &available_families(cx)))
                    .unwrap_or_default();
                self.unavailable = Some((requested.clone(), missing));
            }
            let selected_label = typography_label(if requested == CustomTypography::ID {
                Some(CustomTypography::ID)
            } else {
                active
            });
            state.update(cx, |state, cx| state.set_selected_value(&selected_label, window, cx));
            self.displayed_typography_label = selected_label;
            self._typography_subscription = Some(cx.subscribe(&state, |this, _, event: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(id)) = event {
                    this.displayed_typography_label = *id;
                    if *id == labels::TYPOGRAPHY_CUSTOM {
                        this.select_custom();
                        cx.notify();
                        return;
                    }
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

    fn select_custom(&mut self) {
        let snapshot = self.state.borrow().clone();
        let mut next = snapshot.attempted.unwrap_or(snapshot.persisted);
        if next.custom_typography.is_none() {
            let pairing = typography_pairing(&next.selected_typography).unwrap_or(&TYPOGRAPHY_PAIRINGS[0]);
            let [header, body, code] = pairing.families().map(str::to_owned);
            next.custom_typography = Some(CustomTypography { header, body, code });
        }
        next.selected_typography = CustomTypography::ID.to_owned();
        self.unavailable = None;
        self.unavailable_attempted = false;
        self.selection_recovered = false;
        self.last_edited = EditedPreference::Typography;
        self.edits.on_change(next);
    }

    fn sync_font_pickers(&mut self, fonts: &CustomTypography, window: &mut Window, cx: &mut Context<Self>) {
        let values = fonts.families();
        if let Some(pickers) = &mut self.font_pickers {
            for (picker, value) in pickers.iter_mut().zip(values) {
                if picker.displayed != value {
                    picker.displayed = value.to_owned();
                    picker
                        .select
                        .update(cx, |state, cx| state.set_selected_value(&picker.displayed, window, cx));
                }
            }
            return;
        }
        let mut families = available_families(cx);
        families.sort_unstable();
        families.dedup();
        self.font_pickers = Some(std::array::from_fn(|index| {
            let displayed = values[index].to_owned();
            let select = cx.new(|cx| FontState::new(SearchableVec::new(families.clone()), None, window, cx));
            select.update(cx, |state, cx| state.set_selected_value(&displayed, window, cx));
            let subscription = cx.subscribe(&select, move |this, _, event: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(family)) = event {
                    if let Some(pickers) = this.font_pickers.as_mut() {
                        pickers[index].displayed.clone_from(family);
                    }
                    this.edit_font(index, family);
                    cx.notify();
                }
            });
            FontPicker {
                select,
                displayed,
                _subscription: subscription,
            }
        }));
    }

    fn edit_font(&mut self, index: usize, family: &str) {
        let snapshot = self.state.borrow().clone();
        let mut next = snapshot.attempted.unwrap_or(snapshot.persisted);
        if let Some(fonts) = next.custom_typography.as_mut() {
            let field = [&mut fonts.header, &mut fonts.body, &mut fonts.code];
            family.clone_into(field.into_iter().nth(index).expect("font role index"));
            self.last_edited = EditedPreference::Typography;
            self.edits.on_change(next);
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
        };
        match snapshot.feedback {
            EditFeedback::Pending if self.last_edited == preference => (Some(labels::PENDING.to_owned()), false),
            EditFeedback::AppliedLive if self.last_edited == preference => (Some(saved.to_owned()), false),
            EditFeedback::Failed if self.last_edited == preference => (Some(failed.to_owned()), true),
            _ => (None, false),
        }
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
            .child(aligned_row(label, None, select, cx))
            .when_some(feedback, |row, text| {
                let message = hint(text, cx);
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
            if !self.unavailable_attempted && active_typography(cx) != Some(displayed.selected_typography.as_str()) {
                let missing = typography_pairing(&displayed.selected_typography)
                    .map(|pairing| missing_families(pairing, &available_families(cx)))
                    .unwrap_or_default();
                self.unavailable = Some((displayed.selected_typography.clone(), missing));
            } else if !self.unavailable_attempted {
                self.unavailable = None;
            }
        }
        let typography = if snapshot.feedback == EditFeedback::Failed {
            &snapshot.persisted
        } else {
            displayed
        };
        let custom = (typography.selected_typography == CustomTypography::ID)
            .then_some(typography.custom_typography.as_ref())
            .flatten();
        if let Some(fonts) = custom {
            self.sync_font_pickers(fonts, window, cx);
        }
        let (theme_feedback, theme_retry) = self.feedback(&snapshot, EditedPreference::Theme);
        let (typography_feedback, typography_retry) = self.feedback(&snapshot, EditedPreference::Typography);
        let (Some(theme_select), Some(typography_select)) =
            (self.theme_select.as_ref(), self.typography_select.as_ref())
        else {
            return div().w_full();
        };
        let typography_value = if typography.selected_typography == CustomTypography::ID {
            Some(CustomTypography::ID)
        } else if self.unavailable.is_some() {
            active_typography(cx)
        } else {
            Some(typography.selected_typography.as_str())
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
            self.selection_recovered = true;
        } else if self.selection_recovered {
            if let Some(choice) = active_theme_choice(cx)
                && choice.id == displayed.selected_theme
            {
                theme_select.update(cx, |state, cx| state.set_selected_value(&choice.label, window, cx));
            }
            self.selection_recovered = false;
        }
        let typography_label = typography_label(typography_value);
        if self.displayed_typography_label != typography_label {
            typography_select.update(cx, |state, cx| state.set_selected_value(&typography_label, window, cx));
            self.displayed_typography_label = typography_label;
        }
        let preview = custom.map(CustomTypography::families).or_else(|| {
            typography_value
                .and_then(typography_pairing)
                .map(TypographyPairing::families)
        });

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
                    div().w(px(CONTROL_WIDTH)).child(
                        Select::new(theme_select)
                            .id("settings-appearance-theme")
                            .accessibility_label(labels::COLOR_THEME)
                            .min_h(px(32.0))
                            .rounded(px(2.0))
                            .bg(cx.theme().muted)
                            .border_1()
                            .border_color(cx.theme().border)
                            .w_full(),
                    ),
                    theme_feedback,
                    theme_retry,
                    cx,
                ),
            )
            .child(
                self.preference_row(
                    labels::TYPOGRAPHY,
                    div().w(px(CONTROL_WIDTH)).child(
                        Select::new(typography_select)
                            .id("settings-appearance-typography")
                            .accessibility_label(labels::TYPOGRAPHY)
                            .min_h(px(32.0))
                            .rounded(px(2.0))
                            .bg(cx.theme().muted)
                            .border_1()
                            .border_color(cx.theme().border)
                            .w_full(),
                    ),
                    typography_feedback,
                    typography_retry,
                    cx,
                ),
            )
            .when_some(
                self.font_pickers.as_ref().filter(|_| custom.is_some()),
                |mut area, pickers| {
                    for ((id, label), picker) in FONT_ROLES.into_iter().zip(pickers) {
                        area = area.child(aligned_row(
                            label,
                            None,
                            div().w(px(CONTROL_WIDTH)).child(
                                Select::new(&picker.select)
                                    .id(id)
                                    .accessibility_label(label)
                                    .min_h(px(32.0))
                                    .rounded(px(2.0))
                                    .bg(cx.theme().muted)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .w_full(),
                            ),
                            cx,
                        ));
                    }
                    area
                },
            )
            .when_some(preview, |area, families| {
                area.child(crate::application::pairing_preview(
                    cx,
                    families,
                    labels::TYPOGRAPHY_PREVIEW_HEADING,
                    labels::TYPOGRAPHY_PREVIEW_BODY,
                    labels::TYPOGRAPHY_PREVIEW_CODE,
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

fn typography_label(id: Option<&str>) -> &'static str {
    if id == Some(CustomTypography::ID) {
        labels::TYPOGRAPHY_CUSTOM
    } else {
        id.and_then(typography_pairing)
            .unwrap_or(&TYPOGRAPHY_PAIRINGS[0])
            .label
    }
}
