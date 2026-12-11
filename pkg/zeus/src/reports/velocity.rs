use std::collections::HashMap;
use std::sync::Arc;

use aves::flow::{ListTerminalExecutionsInput, dispatch_list_terminal_executions};
use chrono::{NaiveDate, Utc};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, deferred, div, px,
    relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _,
    button::ButtonGroup,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    popover::Popover,
};

use hades::gate::{ReadGateProgressInput, dispatch_read_gate_progress};
use hades::ticket::{ListTicketViewsInput, ProjectId, dispatch_list_ticket_views};
use hades::utils::error::YachError;
use hermes::{PollError, PollKey, PollLease, PollRead};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::project_store::ProjectStore, crate::labels::reports as labels,
};

use super::page::ReportsPage;
use super::queries::ReportRange;
use super::usage_model::naive_date;
use super::velocity_model::{self, GateRead, Segment, SegmentKind, VelocityReport, VelocityRow};
use crate::labels::reports_velocity;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VelocityPreset {
    Days7,
    Weeks4,
    Days90,
}

impl VelocityPreset {
    fn days(self) -> i64 {
        match self {
            Self::Days7 => 7,
            Self::Weeks4 => 28,
            Self::Days90 => 90,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FilterKey {
    project: Option<ProjectId>,
    range: ReportRange,
}

#[derive(Clone)]
struct ReportData {
    report: Option<Arc<VelocityReport>>,
    projects: Vec<(ProjectId, String)>,
    project_read: ProjectReadState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectReadState {
    Pending,
    Failed,
    Ready,
}

fn project_read<T>(projects: Option<Result<T, ()>>) -> Result<T, ProjectReadState> {
    match projects {
        None => Err(ProjectReadState::Pending),
        Some(Err(())) => Err(ProjectReadState::Failed),
        Some(Ok(projects)) => Ok(projects),
    }
}

fn project_read_message(state: ProjectReadState) -> Option<String> {
    match state {
        ProjectReadState::Pending | ProjectReadState::Ready => None,
        ProjectReadState::Failed => Some(labels::error(labels::LEGEND_UNAVAILABLE)),
    }
}

fn report_data(current: Option<ReportData>, retained: Option<ReportData>) -> Option<ReportData> {
    current.filter(|data| data.report.is_some()).or(retained)
}

pub(super) struct VelocityState {
    domains: DomainServices,
    key: FilterKey,
    preset: Option<VelocityPreset>,
    active: bool,
    lease: Option<PollLease<ReportData>>,
    active_key: Option<String>,
    retained: Option<(String, ReportData)>,
    watch: Option<Task<()>>,
    bar_focus: Vec<FocusHandle>,
    scope_open: bool,
    show_custom: bool,
    picker: Option<Entity<DatePickerState>>,
    picker_subscription: Option<Subscription>,
    project_subscription: Option<Subscription>,
}

impl VelocityState {
    pub(super) fn new(domains: &DomainServices) -> Self {
        Self {
            domains: domains.clone(),
            key: FilterKey {
                project: None,
                range: ReportRange::preset_days(28, Utc::now().date_naive()),
            },
            preset: Some(VelocityPreset::Weeks4),
            active: false,
            lease: None,
            active_key: None,
            retained: None,
            watch: None,
            bar_focus: Vec::new(),
            scope_open: false,
            show_custom: false,
            picker: None,
            picker_subscription: None,
            project_subscription: None,
        }
    }

    pub(super) fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<ReportsPage>) {
        if self.picker.is_some() {
            return;
        }
        let picker = cx.new(|cx| DatePickerState::range(window, cx));
        let subscription = cx.subscribe(&picker, |page: &mut ReportsPage, _, event: &DatePickerEvent, cx| {
            let DatePickerEvent::Change(value) = event;
            if let (Some(from), Some(to)) = (value.start(), value.end())
                && let (Some(from), Some(to)) = (
                    naive_date(from.year(), from.month(), from.day()),
                    naive_date(to.year(), to.month(), to.day()),
                )
            {
                page.velocity.set_custom_range(from, to, cx);
            }
        });
        self.picker = Some(picker);
        self.picker_subscription = Some(subscription);
        self.project_subscription = ProjectStore::global(cx).map(|store| {
            cx.observe(&store, |page: &mut ReportsPage, _, cx| {
                if page.velocity.active {
                    if let Some(lease) = &page.velocity.lease {
                        lease.refresh();
                    }
                    cx.notify();
                }
            })
        });
    }

    pub(super) fn activate(&mut self, cx: &mut Context<ReportsPage>) {
        self.active = true;
        self.retain_latest();
        self.watch = None;
        self.lease = None;
        let key = self.key.clone();
        let requests = self.domains.requests.clone();
        let preset = self.preset;
        let store = self.domains.store.clone();
        let project_key = key.project.as_ref().map_or("all", |id| id.0.as_str());
        let range_key = match preset {
            Some(preset) => preset.days().to_string(),
            None => [key.range.from_ms.to_string(), key.range.to_ms.to_string()].join("-"),
        };
        let discriminator = [project_key, &range_key].join("|");
        self.active_key = Some(discriminator.clone());
        if !key.range.is_ordered() {
            cx.notify();
            return;
        }
        let read: PollRead<ReportData> = Arc::new(move || {
            let requests = requests.clone();
            let task_key = key.clone();
            let store = store.clone();
            Box::pin(async move {
                let range = preset.map_or(task_key.range, |preset| {
                    ReportRange::preset_days(preset.days(), Utc::now().date_naive())
                });
                let projects = match project_read(store.projects()) {
                    Ok(projects) => projects,
                    Err(project_read) => {
                        return Ok(ReportData {
                            report: None,
                            projects: Vec::new(),
                            project_read,
                        });
                    }
                };
                let projects = projects
                    .into_iter()
                    .map(|project| (ProjectId(project.id), project.name))
                    .collect();
                let views = dispatch_list_ticket_views(
                    &requests,
                    ListTicketViewsInput {
                        project_id: task_key.project.as_ref().map(|id| id.0.clone()),
                    },
                )
                .await
                .map_err(|error| PollError::from(YachError::from(error)))?
                .tickets;
                let executions = dispatch_list_terminal_executions(&requests, ListTerminalExecutionsInput {})
                    .await
                    .map_err(|error| PollError::from(YachError::from(error)))?
                    .executions;
                let mut gates = HashMap::new();
                for (ticket_id, stage_number) in velocity_model::candidate_stages(&views) {
                    let result = dispatch_read_gate_progress(
                        &requests,
                        ReadGateProgressInput {
                            ticket_id: ticket_id.clone(),
                            stage_number,
                        },
                    )
                    .await;
                    gates.insert(
                        (ticket_id, stage_number),
                        match result {
                            Ok(output) => GateRead::Progress(output.progress.map(Box::new)),
                            Err(_) => GateRead::Failed,
                        },
                    );
                }
                Ok(ReportData {
                    report: Some(Arc::new(velocity_model::build_report(
                        &views,
                        &velocity_model::index_executions(&executions),
                        &gates,
                        range,
                    ))),
                    projects,
                    project_read: ProjectReadState::Ready,
                })
            })
        });
        let lease = self
            .domains
            .poller
            .register(PollKey::<ReportData>::new("velocity", &discriminator), read);
        let mut changes = lease.subscribe();
        self.watch = Some(cx.spawn(async move |weak, cx| {
            while changes.changed().await.is_ok() {
                if weak
                    .update(cx, |page, cx| {
                        page.velocity.retain_latest();
                        page.velocity.sync_bar_focus(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.lease = Some(lease);
        self.sync_bar_focus(cx);
        cx.notify();
    }

    fn sync_bar_focus(&mut self, cx: &mut Context<ReportsPage>) {
        let count = self
            .current_data()
            .and_then(|data| data.report)
            .map_or(0, |report| report.rows.len());
        while self.bar_focus.len() < count {
            self.bar_focus.push(cx.focus_handle());
        }
    }

    pub(super) fn deactivate(&mut self) {
        self.active = false;
        self.retain_latest();
        self.watch = None;
        self.lease = None;
    }

    fn retain_latest(&mut self) {
        if let (Some(key), Some(data)) = (
            self.active_key.as_ref(),
            self.lease
                .as_ref()
                .and_then(PollLease::latest)
                .and_then(|reading| reading.value),
        ) && data.report.is_some()
        {
            self.retained = Some((key.clone(), data));
        }
    }

    fn current_data(&self) -> Option<ReportData> {
        let current = self
            .lease
            .as_ref()
            .and_then(PollLease::latest)
            .and_then(|reading| reading.value);
        let retained = self
            .retained
            .as_ref()
            .filter(|(key, _)| Some(key) == self.active_key.as_ref())
            .map(|(_, data)| data.clone());
        report_data(current, retained)
    }

    pub(super) fn select_preset(&mut self, preset: VelocityPreset, cx: &mut Context<ReportsPage>) {
        self.show_custom = false;
        self.preset = Some(preset);
        self.key.range = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
        self.activate(cx);
    }

    pub(super) fn set_custom_range(&mut self, from: NaiveDate, to: NaiveDate, cx: &mut Context<ReportsPage>) {
        self.show_custom = true;
        self.preset = None;
        self.key.range = ReportRange::custom(from, to);
        self.activate(cx);
    }

    pub(super) fn set_scope(&mut self, project_id: Option<ProjectId>, cx: &mut Context<ReportsPage>) {
        self.key.project = project_id;
        self.scope_open = false;
        self.activate(cx);
    }

    fn scope_control(&self, cx: &mut Context<ReportsPage>) -> AnyElement {
        let projects = self
            .current_data()
            .map(|data| data.projects)
            .unwrap_or_default();
        let title = self
            .key
            .project
            .as_ref()
            .and_then(|id| projects.iter().find(|(project, _)| project == id))
            .map_or_else(|| labels::SCOPE_ALL.to_owned(), |(_, name)| name.clone());
        let page = cx.entity().downgrade();
        let open_target = page.clone();
        Popover::new("velocity-scope")
            .open(self.scope_open)
            .on_open_change(move |open, _, cx| {
                let _ = open_target.update(cx, |page, cx| {
                    page.velocity.scope_open = *open;
                    cx.notify();
                });
            })
            .trigger(Button::new("velocity-scope-trigger").label(title).outline())
            .overlay_closable(true)
            .content(move |_, _, _| {
                let all_target = page.clone();
                let mut menu = div().flex().flex_col().child(
                    Button::new("velocity-scope-all")
                        .label(labels::SCOPE_ALL)
                        .on_click(move |_, _, cx| {
                            let _ = all_target.update(cx, |page, cx| page.velocity.set_scope(None, cx));
                        }),
                );
                for (index, (id, name)) in projects.iter().enumerate() {
                    let target = page.clone();
                    let id = id.clone();
                    menu = menu.child(
                        Button::new(("velocity-scope-project", index))
                            .label(name.clone())
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |page, cx| page.velocity.set_scope(Some(id.clone()), cx));
                            }),
                    );
                }
                menu.into_any_element()
            })
            .into_any_element()
    }

    pub(super) fn render_body(&self, cx: &mut Context<ReportsPage>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .child(theme::section_heading(labels::VELOCITY_TITLE)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.period_controls(cx))
                            .child(self.scope_control(cx)),
                    ),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(reports_velocity::INFO),
            );
        let reading = self.lease.as_ref().and_then(PollLease::latest);
        if let Some(error) = reading.as_ref().and_then(|reading| reading.error.as_ref()) {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::error(&error.message)),
            );
        }
        if let Some(message) = reading
            .as_ref()
            .and_then(|reading| reading.value.as_ref())
            .and_then(|data| project_read_message(data.project_read))
        {
            body = body.child(div().text_color(cx.theme().danger).child(message));
        }
        if !self.key.range.is_ordered() {
            body = body.child(labels::RANGE_INVALID);
        } else if let Some(report) = self.current_data().and_then(|data| data.report) {
            body = body.child(self.report_body(&report, cx));
        } else if reading.as_ref().is_none_or(|reading| {
            reading.error.is_none()
                && reading
                    .value
                    .as_ref()
                    .is_none_or(|data| data.project_read == ProjectReadState::Pending)
        }) {
            body = body.child(labels::LOADING);
        } else {
            body = body.child(labels::UNAVAILABLE);
        }
        body
    }

    fn period_controls(&self, cx: &mut Context<ReportsPage>) -> AnyElement {
        let group = ButtonGroup::new("velocity-period")
            .child(
                Button::new("velocity-7d")
                    .label(labels::PERIOD_7D)
                    .selected(self.preset == Some(VelocityPreset::Days7))
                    .on_click(cx.listener(|page, _, _, cx| page.velocity.select_preset(VelocityPreset::Days7, cx))),
            )
            .child(
                Button::new("velocity-4w")
                    .label(labels::PERIOD_4W)
                    .selected(self.preset == Some(VelocityPreset::Weeks4))
                    .on_click(cx.listener(|page, _, _, cx| page.velocity.select_preset(VelocityPreset::Weeks4, cx))),
            )
            .child(
                Button::new("velocity-90d")
                    .label(labels::PERIOD_90D)
                    .selected(self.preset == Some(VelocityPreset::Days90))
                    .on_click(cx.listener(|page, _, _, cx| page.velocity.select_preset(VelocityPreset::Days90, cx))),
            )
            .child(
                Button::new("velocity-custom")
                    .label(labels::PERIOD_CUSTOM)
                    .selected(self.show_custom)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.velocity.show_custom = true;
                        cx.notify();
                    })),
            );
        let mut controls = div().flex().flex_wrap().items_center().gap_2().child(group);
        if let Some(picker) = &self.picker
            && self.show_custom
        {
            controls = controls.child(
                div().w(px(180.0)).child(
                    DatePicker::new(picker)
                        .placeholder(labels::PERIOD_CUSTOM)
                        .w_full(),
                ),
            );
        }
        controls.into_any_element()
    }

    fn report_body(&self, report: &VelocityReport, cx: &mut Context<ReportsPage>) -> AnyElement {
        let elapsed = report.max_elapsed_ms.max(0);
        let hours = (elapsed / 3_600_000 + i64::from(elapsed % 3_600_000 != 0)).max(8);
        const AXIS_INTERVALS: i64 = 8;
        let step = (hours + AXIS_INTERVALS - 1) / AXIS_INTERVALS;
        let scale_ms = (step * AXIS_INTERVALS).saturating_mul(3_600_000);
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(reports_velocity::AXIS)
            .child(
                div()
                    .flex()
                    .pl(px(202.0))
                    .gap_3()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h(px(24.0))
                            .children((0..=AXIS_INTERVALS).map(|tick| {
                                div()
                                    .absolute()
                                    .when(tick == AXIS_INTERVALS, |label| label.right_0())
                                    .when(tick != AXIS_INTERVALS, |label| {
                                        label.left(relative(tick as f32 / AXIS_INTERVALS as f32))
                                    })
                                    .whitespace_nowrap()
                                    .child(labels::axis_hours((tick * step) as _))
                            })),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_shrink_0()
                            .child(reports_velocity::TOTAL),
                    ),
            );
        let mut phases = std::collections::BTreeSet::new();
        for row in &report.rows {
            for segment in &row.segments {
                if segment.kind == SegmentKind::Flow {
                    phases.insert(segment.name.clone());
                }
            }
        }
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .children(
                    phases
                        .into_iter()
                        .map(|name| legend_item(SegmentKind::Flow, name, cx)),
                )
                .child(legend_item(
                    SegmentKind::GateWait,
                    labels::LEGEND_GATE_WAIT.to_owned(),
                    cx,
                )),
        );
        if report.rows.is_empty() {
            body = body.child(labels::EMPTY_VELOCITY);
        }
        for (index, row) in report.rows.iter().enumerate() {
            body = body.child(self.row(index, row, scale_ms, cx));
        }
        if report.excluded_missing_finish > 0 {
            body = body.child(labels::excluded_missing_finish(report.excluded_missing_finish));
        }
        body.into_any_element()
    }

    fn row(&self, index: usize, row: &VelocityRow, max_elapsed: i64, cx: &mut Context<ReportsPage>) -> AnyElement {
        let mut lines: Vec<String> = row
            .segments
            .iter()
            .map(|segment| {
                let name = match segment.kind {
                    SegmentKind::GateWait => labels::LEGEND_GATE_WAIT,
                    SegmentKind::Unavailable => labels::LEGEND_UNAVAILABLE,
                    SegmentKind::Flow => &segment.name,
                };
                labels::segment_label(name, &duration_or_unavailable(segment.duration_ms))
            })
            .collect();
        if row.partial {
            lines.push(labels::PARTIAL.to_owned());
        }
        if row.overlap {
            lines.push(labels::OVERLAP_PARTIAL.to_owned());
        }
        if row.origin.is_none() || row.elapsed_ms.is_none() {
            lines.push(labels::UNTIMED.to_owned());
        }
        let tip = reports_velocity::detail(&row.title, &duration_or_unavailable(row.elapsed_ms), &lines);
        let group = ["velocity-bar-", &index.to_string()].concat();
        let Some(focus) = self.bar_focus.get(index) else {
            return div().into_any_element();
        };
        let mut card = div()
            .id(("velocity-card", index))
            .track_focus(focus)
            .tab_stop(false)
            .absolute()
            .top(relative(1.0))
            .left_0()
            .w(px(300.0))
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_color(cx.theme().secondary_foreground)
            .flex()
            .flex_col()
            .gap_2()
            .opacity(0.0)
            .focus(|style| style.opacity(1.0))
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(row.title.clone())
                    .child(duration_or_unavailable(row.elapsed_ms)),
            );
        for segment in &row.segments {
            let name = match segment.kind {
                SegmentKind::Flow => segment.name.as_str(),
                SegmentKind::GateWait => labels::LEGEND_GATE_WAIT,
                SegmentKind::Unavailable => labels::LEGEND_UNAVAILABLE,
            };
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(segment_shape(
                        div().relative().size(px(12.0)).overflow_hidden(),
                        &segment.kind,
                        &segment.name,
                        cx,
                    ))
                    .child(div().flex_1().child(name.to_owned()))
                    .child(duration_or_unavailable(segment.duration_ms)),
            );
        }
        if row.partial {
            card = card.child(labels::PARTIAL);
        }
        if row.overlap {
            card = card.child(labels::OVERLAP_PARTIAL);
        }
        if row.origin.is_none() || row.elapsed_ms.is_none() {
            card = card.child(labels::UNTIMED);
        }
        div()
            .id(("velocity-row", index))
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(190.0)).flex_shrink_0().child(row.title.clone()))
                    .child(
                        div()
                            .id(("velocity-bar", index))
                            .track_focus(focus)
                            .tab_stop(true)
                            .group(group)
                            .aria_label(tip.clone())
                            .relative()
                            .flex_1()
                            .h(px(32.0))
                            .children(
                                row.segments
                                    .iter()
                                    .filter(|segment| {
                                        segment.start_offset_ms.is_some()
                                            && (!matches!(&segment.kind, SegmentKind::GateWait)
                                                || segment.duration_ms != Some(0))
                                    })
                                    .map(|segment| segment_view(segment, max_elapsed, cx)),
                            )
                            .child(deferred(card).with_priority(1)),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_shrink_0()
                            .child(duration_or_unavailable(row.elapsed_ms)),
                    ),
            )
            .into_any_element()
    }
}

fn duration_or_unavailable(value: Option<i64>) -> String {
    value.map_or_else(|| labels::UNAVAILABLE.to_owned(), labels::duration)
}

fn segment_view(segment: &Segment, max_elapsed: i64, cx: &mut Context<ReportsPage>) -> AnyElement {
    let denominator = max_elapsed.max(1) as f32;
    let start = (segment.start_offset_ms.unwrap_or(0).max(0) as f32 / denominator).clamp(0.0, 1.0);
    let width = (segment.duration_ms.unwrap_or(0).max(0) as f32 / denominator).clamp(0.0, 1.0 - start);
    let bar = div()
        .absolute()
        .left(relative(start))
        .h_full()
        .overflow_hidden()
        .w(relative(width))
        .min_w(px(3.0));
    segment_shape(bar, &segment.kind, &segment.name, cx).into_any_element()
}

fn legend_item(kind: SegmentKind, label: String, cx: &mut Context<ReportsPage>) -> AnyElement {
    let swatch = segment_shape(div().relative().size(px(14.0)).overflow_hidden(), &kind, &label, cx);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(swatch)
        .child(label)
        .into_any_element()
}

fn phase_index(name: &str) -> usize {
    match name {
        "Explore" => 0,
        "Plan" => 1,
        "Code+Review" => 2,
        "Land" => 3,
        "Just do it" => 4,
        _ => {
            5 + name.bytes().fold(0usize, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(usize::from(byte))
            }) % 3
        }
    }
}

fn segment_shape(bar: gpui::Div, kind: &SegmentKind, name: &str, cx: &mut Context<ReportsPage>) -> gpui::Div {
    match kind {
        SegmentKind::Flow => bar
            .bg([
                cx.theme().cyan,
                cx.theme().magenta,
                cx.theme().blue,
                cx.theme().green,
                cx.theme().yellow,
                cx.theme().danger,
                cx.theme().warning,
                cx.theme().primary,
            ][phase_index(name)])
            .border_r_1()
            .border_color(cx.theme().background),
        SegmentKind::GateWait => bar
            .bg(cx.theme().muted)
            .border_1()
            .border_color(cx.theme().muted_foreground)
            .children((0..8).map(|i| {
                div()
                    .absolute()
                    .left(relative(i as f32 / 8.0))
                    .w(px(1.0))
                    .h_full()
                    .bg(cx.theme().muted_foreground)
            })),
        SegmentKind::Unavailable => bar
            .children((0..16).map(|i| {
                div()
                    .absolute()
                    .left(relative(i as f32 / 16.0))
                    .top_0()
                    .w(relative(1.0 / 32.0))
                    .h(px(1.0))
                    .bg(cx.theme().muted_foreground)
            }))
            .children((0..16).map(|i| {
                div()
                    .absolute()
                    .left(relative(i as f32 / 16.0))
                    .bottom_0()
                    .w(relative(1.0 / 32.0))
                    .h(px(1.0))
                    .bg(cx.theme().muted_foreground)
            })),
    }
}

#[cfg(test)]
mod tests {
    use super::{ProjectReadState, ReportData, phase_index, project_read, project_read_message, report_data};
    use crate::reports::velocity_model::VelocityReport;
    use std::sync::Arc;

    #[test]
    fn project_read_pending_failure_and_recovery_are_distinct() {
        assert_eq!(project_read::<Vec<i32>>(None), Err(ProjectReadState::Pending));
        assert_eq!(project_read::<Vec<i32>>(Some(Err(()))), Err(ProjectReadState::Failed));
        assert_eq!(project_read(Some(Ok(vec![7]))), Ok(vec![7]));
        assert_eq!(project_read_message(ProjectReadState::Pending), None);
        assert_eq!(
            project_read_message(ProjectReadState::Failed).as_deref(),
            Some("Could not load report: Unavailable")
        );
        assert_eq!(project_read_message(ProjectReadState::Ready), None);
    }

    #[test]
    fn project_failure_retains_last_good_report() {
        let failed = ReportData {
            report: None,
            projects: Vec::new(),
            project_read: ProjectReadState::Failed,
        };
        assert!(report_data(Some(failed.clone()), None).is_none());
        let saved = ReportData {
            report: Some(Arc::new(VelocityReport {
                rows: Vec::new(),
                max_elapsed_ms: 42,
                excluded_missing_finish: 0,
            })),
            projects: Vec::new(),
            project_read: ProjectReadState::Ready,
        };
        let shown = report_data(Some(failed.clone()), Some(saved)).unwrap();
        assert_eq!(shown.report.unwrap().max_elapsed_ms, 42);
        assert_eq!(
            project_read_message(failed.project_read).as_deref(),
            Some("Could not load report: Unavailable")
        );
    }
    #[test]
    fn phase_colours_are_stable_and_distinct() {
        assert_eq!(
            ["Explore", "Plan", "Code+Review", "Land", "Just do it"].map(phase_index),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(phase_index("Other"), phase_index("Other"));
        assert!((5..8).contains(&phase_index("Other")));
    }
}
