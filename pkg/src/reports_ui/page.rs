use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _,
    button::{ButtonGroup, ButtonVariants as _},
};

use super::{
    allowance::{AllowanceCompletion, AllowanceState},
    usage::{UsageCompletion, UsageState},
    velocity::{VelocityCompletion, VelocityState},
};
use crate::application_ui::{components::Button, labels::reports as labels, shell::services::DomainServices, theme};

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
}

impl ReportsPage {
    /// Creates the page and starts the default report's first read.
    pub fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            allowance: AllowanceState::new(&domains),
            usage: UsageState::new(&domains),
            velocity: VelocityState::new(&domains),
            selected: ReportsTab::Usage,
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

    fn tabs(&self, cx: &mut Context<Self>) -> ButtonGroup {
        let mut group = ButtonGroup::new("reports-tabs");
        for (id, label, tab) in [
            ("reports-usage", labels::TAB_USAGE, ReportsTab::Usage),
            ("reports-allowance", labels::TAB_ALLOWANCE, ReportsTab::Allowance),
            ("reports-velocity", labels::TAB_VELOCITY, ReportsTab::Velocity),
        ] {
            let selected = self.selected == tab;
            let button = Button::new(id)
                .label(label)
                .selected(selected)
                .on_click(cx.listener(move |page, _, _, cx| page.select(tab, cx)));
            group = group.child(if selected { button.primary() } else { button.outline() });
        }
        group
    }
}

impl Render for ReportsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.usage.ensure_controls(window, cx);
        self.velocity.ensure_controls(window, cx);

        let stamp = match self.selected {
            ReportsTab::Usage => self.usage.last_fetched(),
            ReportsTab::Allowance => self.allowance.last_fetched(),
            ReportsTab::Velocity => self.velocity.last_fetched(),
        }
        .map(|at| labels::last_fetched(&at))
        .unwrap_or_else(|| labels::NEVER_FETCHED.to_owned());
        let slot = match self.selected {
            ReportsTab::Usage => self.usage.far_right_slot(cx),
            ReportsTab::Allowance => self.allowance.far_right_slot(cx),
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
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_4()
                    .pb_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(theme::page_heading(labels::TITLE))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::SUBTITLE),
                            ),
                    )
                    .child(self.tabs(cx))
                    .child(
                        Button::new("reports-refresh")
                            .label(labels::REFRESH)
                            .outline()
                            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(stamp))
                    .child(div().flex_1())
                    .children(slot),
            )
            .child(
                div()
                    .id("reports-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt_6()
                    .child(body),
            )
    }
}
