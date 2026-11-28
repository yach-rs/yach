use crate::components::layout;
use crate::components::project_store::ProjectStore;
use gpui::{
    Context, Div, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use hermes::GlobalUnit;

use super::{
    allowance::{AllowanceCompletion, AllowanceState},
    usage::{UsageCompletion, UsageState},
    velocity::{VelocityCompletion, VelocityState},
};
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::components::Destination,
    crate::components::nav_button, crate::labels::reports as labels,
};
use {
    crate::components::frame::TabIcon, crate::components::frame::cycled, crate::components::frame::icon_segment,
    crate::components::frame::nav_group, crate::components::frame::tab_group,
};

/// Navigation the shell performs for the Reports page.
pub enum ReportsPageEvent {
    OpenDashboard,
}

impl EventEmitter<ReportsPageEvent> for ReportsPage {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportsTab {
    Usage,
    Allowance,
    Velocity,
}

pub(super) enum ReportsCompletion {
    Allowance(AllowanceCompletion),
    Usage(UsageCompletion),
    Velocity(VelocityCompletion),
}

/// Retains the independent report states and their shared frame.
pub struct ReportsPage {
    pub(super) allowance: AllowanceState,
    pub(super) usage: UsageState,
    pub(super) velocity: VelocityState,
    pub(super) selected: ReportsTab,
    _models: Option<Subscription>,
}

impl ReportsPage {
    /// Creates the page and starts the default report's first read.
    pub fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            allowance: AllowanceState::new(&domains),
            usage: UsageState::new(&domains),
            velocity: VelocityState::new(&domains),
            selected: ReportsTab::Usage,
            _models: ProjectStore::watch_global(GlobalUnit::Models, cx, |_, cx| cx.notify()),
        };
        if !page.usage.has_fetched() {
            page.usage.fetch(cx);
        }
        page
    }

    pub(super) fn complete(&mut self, completion: ReportsCompletion, cx: &mut Context<Self>) {
        match completion {
            ReportsCompletion::Allowance(completion) => self.allowance.apply(completion, cx),
            ReportsCompletion::Usage(completion) => self.usage.apply(completion, cx),
            ReportsCompletion::Velocity(completion) => self.velocity.apply(completion, cx),
        }
        cx.notify();
    }

    /// Moves `step` tabs along, wrapping at either end (Ctrl+Tab, Ctrl+Shift+Tab).
    pub fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let tabs = [ReportsTab::Usage, ReportsTab::Allowance, ReportsTab::Velocity];
        if let Some(tab) = cycled(&tabs, Some(&self.selected), step) {
            self.select(tab, cx);
        }
    }

    fn select(&mut self, tab: ReportsTab, cx: &mut Context<Self>) {
        self.selected = tab;
        match tab {
            ReportsTab::Usage if !self.usage.has_fetched() => self.usage.fetch(cx),
            ReportsTab::Allowance if !self.allowance.has_fetched() => self.allowance.fetch(cx),
            ReportsTab::Velocity if !self.velocity.has_fetched() => self.velocity.fetch(cx),
            _ => {}
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.selected {
            ReportsTab::Usage => self.usage.fetch(cx),
            ReportsTab::Allowance => self.allowance.fetch(cx),
            ReportsTab::Velocity => self.velocity.fetch(cx),
        }
        cx.notify();
    }

    /// The shared view tabs: Usage, Allowance, Velocity.
    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let mut group = tab_group(cx);
        for (index, (id, label, tab)) in [
            ("reports-usage", labels::TAB_USAGE, ReportsTab::Usage),
            ("reports-allowance", labels::TAB_ALLOWANCE, ReportsTab::Allowance),
            ("reports-velocity", labels::TAB_VELOCITY, ReportsTab::Velocity),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = self.selected == tab;
            let segment = icon_segment(
                id,
                label,
                Icon::new(IconName::ChartPie),
                TabIcon::Now,
                true,
                selected,
                index == 0,
                cx,
            );
            group = group.child(segment.on_click(cx.listener(move |page, _, _, cx| page.select(tab, cx))));
        }
        group
    }
}

impl Render for ReportsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.usage.ensure_controls(window, cx);
        self.velocity.ensure_controls(window, cx);

        let stamp = match self.selected {
            ReportsTab::Usage => self
                .usage
                .last_fetched()
                .map(|at| labels::last_fetched(&at)),
            ReportsTab::Allowance => self
                .allowance
                .last_fetched()
                .map(|at| labels::allowance_last_fetched(&at)),
            ReportsTab::Velocity => self
                .velocity
                .last_fetched()
                .map(|at| labels::last_fetched(&at)),
        }
        .unwrap_or_else(|| labels::NEVER_FETCHED.to_owned());
        let slot = match self.selected {
            ReportsTab::Usage | ReportsTab::Allowance => None,
            ReportsTab::Velocity => self.velocity.far_right_slot(cx),
        };
        let body = match self.selected {
            ReportsTab::Usage => self.usage.render_body(cx).into_any_element(),
            ReportsTab::Allowance => self.allowance.render_body(cx).into_any_element(),
            ReportsTab::Velocity => self.velocity.render_body(cx).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .gap(px(28.0))
            .child(layout::page_header(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h_full()
                    .child(nav_group([nav_button(
                        "reports-dashboard",
                        Destination::Dashboard,
                        labels::DASHBOARD,
                    )
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(ReportsPageEvent::OpenDashboard)),
                    )]))
                    .child(div().flex_1())
                    .child(self.tabs(cx))
                    .child(
                        Button::new("reports-refresh")
                            .label(labels::REFRESH)
                            .outline()
                            .small()
                            .tooltip(stamp)
                            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                    ),
                cx,
            ))
            .child(
                div()
                    .id("reports-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    // Readouts and report controls live in the page, not the bar.
                    .children(slot.map(|slot| div().flex().justify_end().child(slot)))
                    .child(match self.selected {
                        ReportsTab::Usage | ReportsTab::Allowance => div()
                            .flex()
                            .justify_center()
                            .w_full()
                            .child(div().w_full().min_w_0().max_w(px(1600.0)).child(body))
                            .into_any_element(),
                        ReportsTab::Velocity => body,
                    }),
            )
    }
}
