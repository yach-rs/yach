use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::ActiveTheme as _;
use hermes::GlobalUnit;

use super::{
    allowance::{AllowanceChart, AllowanceState},
    usage_provider::UsageProviderState,
    usage_work::UsageWorkState,
    velocity::VelocityState,
};
use crate::application::shell::services::DomainServices;
use crate::application::theme;
use crate::components::project_store::ProjectStore;
use crate::labels::reports as labels;

/// The reports available from the Machine dashboard action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    UsageByWork,
    UsageByProvider,
    AllowanceBurn,
    AllowancePace,
    Velocity,
}

impl Report {
    pub(crate) const ALL: [Self; 5] = [
        Self::UsageByWork,
        Self::UsageByProvider,
        Self::AllowanceBurn,
        Self::AllowancePace,
        Self::Velocity,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::UsageByWork => labels::USAGE_BY_WORK,
            Self::UsageByProvider => labels::USAGE_BY_PROVIDER,
            Self::AllowanceBurn => labels::ALLOWANCE_BURN,
            Self::AllowancePace => labels::ALLOWANCE_PACE,
            Self::Velocity => labels::TAB_VELOCITY,
        }
    }

    fn is_allowance(self) -> bool {
        matches!(self, Self::AllowanceBurn | Self::AllowancePace)
    }
}

/// Retains report data as the dashboard switches between reports and project work.
pub(crate) struct ReportsPage {
    pub(super) allowance: AllowanceState,
    pub(super) usage_work: UsageWorkState,
    pub(super) usage_provider: UsageProviderState,
    pub(super) velocity: VelocityState,
    selected: Report,
    visible: bool,
    _models: Option<Subscription>,
}

impl ReportsPage {
    pub(crate) fn new(domains: DomainServices, report: Report, cx: &mut Context<Self>) -> Self {
        Self {
            allowance: AllowanceState::new(&domains),
            usage_work: UsageWorkState::new(&domains),
            usage_provider: UsageProviderState::new(&domains),
            velocity: VelocityState::new(&domains),
            selected: report,
            visible: false,
            _models: ProjectStore::watch_global(GlobalUnit::Models, cx, |_, cx| cx.notify()),
        }
    }

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.activate_selected(cx);
        } else {
            self.allowance.deactivate();
            self.usage_work.deactivate();
            self.usage_provider.deactivate();
            self.velocity.deactivate();
        }
        cx.notify();
    }

    pub(crate) fn select(&mut self, report: Report, cx: &mut Context<Self>) {
        if self.selected == report {
            return;
        }
        let shared_allowance = self.selected.is_allowance() && report.is_allowance();
        if self.visible && !shared_allowance {
            match self.selected {
                Report::UsageByWork => self.usage_work.deactivate(),
                Report::UsageByProvider => self.usage_provider.deactivate(),
                Report::AllowanceBurn | Report::AllowancePace => self.allowance.deactivate(),
                Report::Velocity => self.velocity.deactivate(),
            }
        }
        self.selected = report;
        if self.visible && !shared_allowance {
            self.activate_selected(cx);
        }
        cx.notify();
    }

    fn activate_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected {
            Report::UsageByWork => self.usage_work.activate(cx),
            Report::UsageByProvider => self.usage_provider.activate(cx),
            Report::AllowanceBurn | Report::AllowancePace => self.allowance.activate(cx),
            Report::Velocity => self.velocity.activate(cx),
        }
    }
}

impl Render for ReportsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.selected {
            Report::UsageByWork => {
                self.usage_work.ensure_controls(window, cx);
                self.usage_work
                    .render_body(self.selected.label(), cx)
                    .into_any_element()
            }
            Report::UsageByProvider => {
                self.usage_provider.ensure_controls(window, cx);
                self.usage_provider
                    .render_body(self.selected.label(), cx)
                    .into_any_element()
            }
            Report::Velocity => {
                self.velocity.ensure_controls(window, cx);
                self.velocity.render_body(cx).into_any_element()
            }
            Report::AllowanceBurn | Report::AllowancePace => {
                let chart = if self.selected == Report::AllowanceBurn {
                    AllowanceChart::Burn
                } else {
                    AllowanceChart::Pace
                };
                self.allowance.render_body(chart, cx).into_any_element()
            }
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
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .gap_3()
            .children(
                self.selected
                    .is_allowance()
                    .then(|| theme::section_heading(self.selected.label())),
            )
            .child(
                div()
                    .id("reports-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(div().flex_shrink_0().w_full().child(body)),
            )
    }
}
