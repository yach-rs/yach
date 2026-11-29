//! Settings → Notifications: one switch per catalog route, grouped, with search, a category filter and
//! an enabled-only toggle. The master switch above it is the Desktop area.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, IntoElement, Render, Subscription, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    switch::Switch,
};
use tokio::{runtime::Handle, sync::watch};

use aves::bus::BusRpcContext;

use crate::labels::notifications as labels;
use crate::settings::edit::{
    ApplyBehavior, CommitTrigger, EditFeedback, EditSnapshot, LiveEditController, save_section,
};
use {
    crate::components::Button, crate::components::Input, crate::components::InputEvent, crate::components::InputState,
};
use {crate::settings::store::NOTIFICATIONS_SECTION, crate::settings::store::NotificationRouteSettings};
use {
    crate::utils::notification_catalog::NotificationGroup, crate::utils::notification_catalog::NotificationRoute,
    crate::utils::notification_catalog::ROUTES as NOTIFICATION_ROUTES,
};

use super::types::{Area, AreaView, hint};

pub(super) const AREA: Area = Area::Notifications;

/// Width of the left-hand label column, matching the master switch row above.
const LABEL_WIDTH: f32 = 320.0;
const CATEGORY_WIDTH: f32 = 200.0;

type CategoryState = SelectState<SearchableVec<&'static str>>;

struct NotificationsArea {
    edits: Arc<LiveEditController<NotificationRouteSettings>>,
    state: watch::Receiver<EditSnapshot<NotificationRouteSettings>>,
    search: Option<Entity<InputState>>,
    category: Option<Entity<CategoryState>>,
    group: Option<NotificationGroup>,
    enabled_only: bool,
    _subscriptions: Vec<Subscription>,
}

impl NotificationsArea {
    fn new(
        runtime: &Handle,
        context: BusRpcContext,
        mut routes: watch::Receiver<NotificationRouteSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = routes.borrow_and_update().clone();
        let edits = Arc::new(LiveEditController::new(
            runtime,
            initial,
            CommitTrigger::Change,
            ApplyBehavior::Live,
            move |next| save_section(context.clone(), NOTIFICATIONS_SECTION, next),
        ));
        let state = edits.subscribe();
        let external = Arc::clone(&edits);
        cx.spawn(async move |weak, app| {
            while routes.changed().await.is_ok() {
                external.external_update(routes.borrow_and_update().clone());
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        let mut updates = edits.subscribe();
        cx.spawn(async move |weak, app| {
            while updates.changed().await.is_ok() {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        Self {
            edits,
            state,
            search: None,
            category: None,
            group: None,
            enabled_only: false,
            _subscriptions: Vec::new(),
        }
    }

    /// The controls need a window, so they are made on first render.
    fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SETTINGS_SEARCH));
            self._subscriptions
                .push(cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }));
            self.search = Some(search);
        }
        if self.category.is_none() {
            let mut choices = vec![labels::SETTINGS_ALL_GROUPS];
            choices.extend(NotificationGroup::ALL.map(NotificationGroup::title));
            let category = cx.new(|cx| CategoryState::new(SearchableVec::new(choices), None, window, cx));
            category.update(cx, |state, cx| {
                state.set_selected_value(&labels::SETTINGS_ALL_GROUPS, window, cx)
            });
            self._subscriptions
                .push(cx.subscribe(&category, |this, _, event: &SelectEvent<_>, cx| {
                    let SelectEvent::Confirm(choice) = event;
                    this.group = choice.and_then(|title| {
                        NotificationGroup::ALL
                            .into_iter()
                            .find(|group| group.title() == title)
                    });
                    cx.notify();
                }));
            self.category = Some(category);
        }
    }

    /// The value the switches show: a failed save falls back to what is stored.
    fn current(&self) -> NotificationRouteSettings {
        let snapshot = self.state.borrow();
        if snapshot.feedback == EditFeedback::Failed {
            snapshot.persisted.clone()
        } else {
            snapshot
                .attempted
                .clone()
                .unwrap_or_else(|| snapshot.persisted.clone())
        }
    }

    fn toggle(&mut self, route: &'static NotificationRoute, on: bool, cx: &mut Context<Self>) {
        let mut next = self.current();
        if on == route.default_on {
            next.routes.remove(route.id);
        } else {
            next.routes.insert(route.id.to_owned(), on);
        }
        self.edits.on_change(next);
        cx.notify();
    }

    fn matches(&self, route: &NotificationRoute, settings: &NotificationRouteSettings, query: &str) -> bool {
        self.group.is_none_or(|group| group == route.group)
            && (!self.enabled_only || route.enabled(settings))
            && (query.is_empty()
                || route.title.to_lowercase().contains(query)
                || route.description.to_lowercase().contains(query))
    }

    fn filters(&self, shown: usize, cx: &mut Context<Self>) -> AnyElement {
        let mut controls = div().flex_1().min_w_0().flex().flex_col().gap(px(8.0));
        if let Some(search) = &self.search {
            controls = controls.child(
                div().w_full().child(
                    Input::new(search)
                        .aria_label(labels::SETTINGS_SEARCH)
                        .rounded(px(2.0))
                        .min_h(px(32.0))
                        .w_full(),
                ),
            );
        }
        let mut options = div().flex().items_center().flex_wrap().gap(px(12.0));
        if let Some(category) = &self.category {
            options = options.child(
                div().w(px(CATEGORY_WIDTH)).flex_shrink_0().child(
                    Select::new(category)
                        .id("settings-notifications-category")
                        .accessibility_label(labels::SETTINGS_ALL_GROUPS)
                        .min_h(px(32.0))
                        .rounded(px(2.0))
                        .bg(cx.theme().muted)
                        .border_1()
                        .border_color(cx.theme().border)
                        .w_full(),
                ),
            );
        }
        options = options
            .child(
                Switch::new("settings-notifications-enabled-only")
                    .checked(self.enabled_only)
                    .label(labels::SETTINGS_ENABLED_ONLY)
                    .accessibility_label(labels::SETTINGS_ENABLED_ONLY)
                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                        this.enabled_only = *value;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::settings_count(shown, NOTIFICATION_ROUTES.len())),
            );
        labeled_row(
            labels::SETTINGS_FILTERS,
            labels::SETTINGS_FILTERS_HINT,
            controls.child(options),
            cx,
        )
    }

    fn group_row(
        &self,
        group: NotificationGroup,
        routes: &[&'static NotificationRoute],
        settings: &NotificationRouteSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut switches = div().flex_1().min_w_0().flex().flex_col().gap(px(12.0));
        for route in routes.iter().copied() {
            switches = switches.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        Switch::new(route.id)
                            .checked(route.enabled(settings))
                            .label(route.title)
                            .accessibility_label(route.title)
                            .on_change(cx.listener(move |this, value: &bool, _, cx| this.toggle(route, *value, cx))),
                    )
                    .child(div().pl(px(44.0)).child(hint(route.description, cx))),
            );
        }
        labeled_row(group.title(), labels::settings_group_count(routes.len()), switches, cx)
    }
}

/// Label and supporting text on the left, controls on the right, ruled underneath.
fn labeled_row(
    label: &'static str,
    supporting: impl Into<gpui::SharedString>,
    controls: impl IntoElement,
    cx: &App,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(24.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(label)
                .child(hint(supporting, cx)),
        )
        .child(controls)
        .into_any_element()
}

impl Render for NotificationsArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_controls(window, cx);
        let settings = self.current();
        let query = self
            .search
            .as_ref()
            .map(|search| search.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let groups: Vec<_> = NotificationGroup::ALL
            .into_iter()
            .map(|group| {
                let routes: Vec<_> = NOTIFICATION_ROUTES
                    .into_iter()
                    .filter(|route| route.group == group && self.matches(route, &settings, &query))
                    .collect();
                (group, routes)
            })
            .filter(|(_, routes)| !routes.is_empty())
            .collect();
        let shown = groups.iter().map(|(_, routes)| routes.len()).sum();
        let feedback = self.state.borrow().feedback;

        let mut area = div()
            .w_full()
            .flex()
            .flex_col()
            .child(hint(labels::SETTINGS_INTRO, cx))
            .child(self.filters(shown, cx));
        if groups.is_empty() {
            area = area.child(
                div()
                    .py(px(12.0))
                    .child(hint(labels::SETTINGS_NONE_MATCH, cx)),
            );
        }
        for (group, routes) in &groups {
            area = area.child(self.group_row(*group, routes, &settings, cx));
        }
        if feedback == EditFeedback::Failed {
            area = area.child(
                div()
                    .pt(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::SETTINGS_SAVE_FAILED),
                    )
                    .child(
                        Button::new("settings-notifications-retry")
                            .text()
                            .label(labels::SETTINGS_RETRY)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edits.retry();
                                cx.notify();
                            })),
                    ),
            );
        }
        area
    }
}

pub(super) fn view(
    cx: &mut App,
    runtime: &Handle,
    context: BusRpcContext,
    routes: watch::Receiver<NotificationRouteSettings>,
) -> AreaView {
    cx.new(|cx| NotificationsArea::new(runtime, context, routes, cx))
        .into()
}
