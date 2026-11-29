use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use hermes::GlobalUnit;

use super::{
    allowance::{AllowanceChart, AllowanceCompletion, AllowanceState},
    usage::{UsageCompletion, UsageState},
    velocity::{VelocityCompletion, VelocityState},
};
use crate::application::shell::services::DomainServices;
use crate::application::theme;
use crate::components::{Button, project_store::ProjectStore};
use crate::labels::reports as labels;

/// The reports available from the Machine dashboard action.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Report {
    Usage,
    AllowanceBurn,
    AllowancePace,
    Velocity,
}

impl Report {
    pub(crate) const ALL: [Self; 4] = [Self::Usage, Self::AllowanceBurn, Self::AllowancePace, Self::Velocity];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Usage => labels::TAB_USAGE,
            Self::AllowanceBurn => labels::ALLOWANCE_BURN,
            Self::AllowancePace => labels::ALLOWANCE_PACE,
            Self::Velocity => labels::TAB_VELOCITY,
        }
    }
}

pub(super) enum ReportsCompletion {
    Allowance(AllowanceCompletion),
    Usage(UsageCompletion),
    Velocity(VelocityCompletion),
}

/// Retains report data as the dashboard switches between reports and project work.
pub(crate) struct ReportsPage {
    pub(super) allowance: AllowanceState,
    pub(super) usage: UsageState,
    pub(super) velocity: VelocityState,
    selected: Report,
    _models: Option<Subscription>,
}

impl ReportsPage {
    pub(crate) fn new(domains: DomainServices, report: Report, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            allowance: AllowanceState::new(&domains),
            usage: UsageState::new(&domains),
            velocity: VelocityState::new(&domains),
            selected: report,
            _models: ProjectStore::watch_global(GlobalUnit::Models, cx, |_, cx| cx.notify()),
        };
        page.select(report, cx);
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

    pub(crate) fn select(&mut self, report: Report, cx: &mut Context<Self>) {
        self.selected = report;
        let fetched = match report {
            Report::Usage => self.usage.has_fetched(),
            Report::AllowanceBurn | Report::AllowancePace => self.allowance.has_fetched(),
            Report::Velocity => self.velocity.has_fetched(),
        };
        if !fetched {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.selected {
            Report::Usage => self.usage.fetch(cx),
            Report::AllowanceBurn | Report::AllowancePace => self.allowance.fetch(cx),
            Report::Velocity => self.velocity.fetch(cx),
        }
        cx.notify();
    }

    fn refresh_button(&self, cx: &mut Context<Self>) -> Button {
        let stamp = match self.selected {
            Report::Usage => self
                .usage
                .last_fetched()
                .map(|at| labels::last_fetched(&at)),
            Report::AllowanceBurn | Report::AllowancePace => self
                .allowance
                .last_fetched()
                .map(|at| labels::allowance_last_fetched(&at)),
            Report::Velocity => self
                .velocity
                .last_fetched()
                .map(|at| labels::last_fetched(&at)),
        }
        .unwrap_or_else(|| labels::NEVER_FETCHED.to_owned());
        Button::new("reports-refresh")
            .label(labels::REFRESH)
            .outline()
            .small()
            .tooltip(stamp)
            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx)))
    }
}

impl Render for ReportsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.selected {
            Report::Usage => {
                self.usage.ensure_controls(window, cx);
                self.usage.render_body(cx).into_any_element()
            }
            Report::Velocity => {
                self.velocity.ensure_controls(window, cx);
                self.velocity.render_body(cx).into_any_element()
            }
            Report::AllowanceBurn => self
                .allowance
                .render_body(AllowanceChart::Burn, cx)
                .into_any_element(),
            Report::AllowancePace => self
                .allowance
                .render_body(AllowanceChart::Pace, cx)
                .into_any_element(),
        };
        let slot = if self.selected == Report::Velocity {
            self.velocity.far_right_slot(cx)
        } else {
            None
        };
        let body = if self.selected == Report::Velocity {
            body
        } else {
            div()
                .flex()
                .justify_center()
                .w_full()
                .child(div().w_full().min_w_0().max_w(px(1600.0)).child(body))
                .into_any_element()
        };
        let refresh = self.refresh_button(cx);
        let mut header = div().flex().items_center().justify_between();
        header = if self.selected == Report::Usage {
            header.justify_end()
        } else {
            header.child(theme::section_heading(self.selected.label()))
        };
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .gap_3()
            .child(header.child(refresh))
            .child(
                div()
                    .id("reports-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .children(slot.map(|slot| div().flex().justify_end().child(slot)))
                    .child(body),
            )
    }
}
