use std::collections::HashMap;

use aves::flow::{ListTerminalExecutionsInput, dispatch_list_terminal_executions};
use chrono::{DateTime, NaiveDate, Utc};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _,
    button::ButtonGroup,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    popover::Popover,
};

use hades::gate::{ReadGateProgressInput, dispatch_read_gate_progress};
use hades::ticket::{ListTicketViewsInput, ProjectId, dispatch_list_ticket_views};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::project_store::ProjectStore, crate::labels::reports as labels,
};

use super::page::{ReportsCompletion, ReportsPage};
use super::queries::ReportRange;
use super::usage::naive_date;
use super::velocity_model::{self, GateRead, Segment, SegmentKind, VelocityReport, VelocityRow};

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

struct ReportData {
    report: VelocityReport,
    projects: Vec<(ProjectId, String)>,
}

pub(super) struct VelocityCompletion {
    generation: u64,
    key: FilterKey,
    result: Result<ReportData, String>,
}

pub(super) struct VelocityState {
    domains: DomainServices,
    key: FilterKey,
    preset: Option<VelocityPreset>,
    generation: u64,
    attempted: bool,
    loading: bool,
    data: Option<(FilterKey, ReportData, DateTime<Utc>)>,
    error: Option<String>,
    selected: Option<usize>,
    scope_open: bool,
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
            generation: 0,
            attempted: false,
            loading: false,
            data: None,
            error: None,
            selected: None,
            scope_open: false,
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
                if page.velocity.has_fetched() {
                    page.velocity.fetch(cx);
                }
            })
        });
    }

    pub(super) fn fetch(&mut self, cx: &mut Context<ReportsPage>) {
        if let Some(preset) = self.preset {
            self.key.range = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
        }
        self.generation = self.generation.wrapping_add(1);
        self.attempted = true;
        self.loading = true;
        self.error = None;
        if !self.key.range.is_ordered() {
            self.loading = false;
            self.error = Some(labels::RANGE_INVALID.to_owned());
            cx.notify();
            return;
        }
        let generation = self.generation;
        let key = self.key.clone();
        let requests = self.domains.requests.clone();
        let task_key = key.clone();
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        let task = self.domains.runtime.spawn(async move {
            let views = dispatch_list_ticket_views(
                &requests,
                ListTicketViewsInput {
                    project_id: task_key.project.as_ref().map(|id| id.0.clone()),
                },
            )
            .await
            .map_err(|error| error.to_string())?
            .tickets;
            let executions = dispatch_list_terminal_executions(&requests, ListTerminalExecutionsInput {})
                .await
                .map_err(|error| error.to_string())?
                .executions;
            let projects = projects
                .and_then(Result::ok)
                .ok_or_else(|| labels::UNAVAILABLE.to_owned())?;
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
                report: velocity_model::build_report(
                    &views,
                    &velocity_model::index_executions(&executions),
                    &gates,
                    task_key.range,
                ),
                projects: projects
                    .into_iter()
                    .map(|project| (ProjectId(project.id), project.name))
                    .collect(),
            })
        });
        let page = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = match task.await {
                Ok(result) => result,
                Err(error) => Err(error.to_string()),
            };
            let completion = VelocityCompletion {
                generation,
                key,
                result,
            };
            let _ = page.update(cx, |page, cx| {
                page.complete(ReportsCompletion::Velocity(completion), cx)
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn has_fetched(&self) -> bool {
        self.attempted
    }

    pub(super) fn last_fetched(&self) -> Option<DateTime<Utc>> {
        self.data
            .as_ref()
            .filter(|(key, _, _)| *key == self.key)
            .map(|(_, _, stamp)| *stamp)
    }

    pub(super) fn apply(&mut self, completion: VelocityCompletion, _cx: &mut Context<ReportsPage>) {
        if completion.generation != self.generation || completion.key != self.key {
            return;
        }
        self.loading = false;
        match completion.result {
            Ok(data) => {
                self.data = Some((completion.key, data, Utc::now()));
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn select_preset(&mut self, preset: VelocityPreset, cx: &mut Context<ReportsPage>) {
        self.preset = Some(preset);
        self.key.range = ReportRange::preset_days(preset.days(), Utc::now().date_naive());
        self.selected = None;
        self.fetch(cx);
    }

    pub(super) fn set_custom_range(&mut self, from: NaiveDate, to: NaiveDate, cx: &mut Context<ReportsPage>) {
        self.preset = None;
        self.key.range = ReportRange::custom(from, to);
        self.selected = None;
        self.fetch(cx);
    }

    pub(super) fn set_scope(&mut self, project_id: Option<ProjectId>, cx: &mut Context<ReportsPage>) {
        self.key.project = project_id;
        self.selected = None;
        self.scope_open = false;
        self.fetch(cx);
    }

    pub(super) fn far_right_slot(&self, cx: &mut Context<ReportsPage>) -> Option<AnyElement> {
        let projects = self
            .data
            .as_ref()
            .map(|(_, data, _)| data.projects.clone())
            .unwrap_or_default();
        let title = self
            .key
            .project
            .as_ref()
            .and_then(|id| projects.iter().find(|(project, _)| project == id))
            .map_or_else(|| labels::SCOPE_ALL.to_owned(), |(_, name)| name.clone());
        let page = cx.entity().downgrade();
        let open_target = page.clone();
        Some(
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
                .into_any_element(),
        )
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
                            .flex_col()
                            .child(theme::section_heading(labels::VELOCITY_TITLE))
                            .child(labels::VELOCITY_SUBTITLE),
                    )
                    .child(self.period_controls(cx)),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::REMOTE_TIMING_UNAVAILABLE),
            );
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::error(error)),
            );
        }
        if let Some((_, data, _)) = self.data.as_ref().filter(|(key, _, _)| *key == self.key) {
            body = body.child(self.report_body(&data.report, cx));
        } else if self.loading || !self.attempted {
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
            );
        let mut controls = div().flex().flex_wrap().items_center().gap_2().child(group);
        if let Some(picker) = &self.picker {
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
        let hours = hours + hours % 2;
        let scale_ms = hours.saturating_mul(3_600_000);
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::AXIS_CAPTION)
            .child(
                div()
                    .flex()
                    .pl(px(202.0))
                    .pr(px(92.0))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(24.0))
                            .children((0..=hours / 2).map(|tick| {
                                let hour = tick * 2;
                                div()
                                    .absolute()
                                    .left(relative(hour as f32 / hours as f32))
                                    .child(labels::axis_hours(hour as _))
                            })),
                    ),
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
        body.child(
            div()
                .flex()
                .gap_4()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_3()
                .child(legend_item(SegmentKind::Flow, labels::LEGEND_FLOW, cx))
                .child(legend_item(SegmentKind::GateWait, labels::LEGEND_GATE_WAIT, cx))
                .child(legend_item(SegmentKind::Unavailable, labels::LEGEND_UNAVAILABLE, cx)),
        )
        .into_any_element()
    }

    fn row(&self, index: usize, row: &VelocityRow, max_elapsed: i64, cx: &mut Context<ReportsPage>) -> AnyElement {
        let selected = self.selected == Some(index);
        let mut content = div()
            .id(("velocity-row", index))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .on_click(cx.listener(move |page, _, _, cx| {
                page.velocity.selected = Some(index);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(190.0)).flex_shrink_0().child(row.title.clone()))
                    .child(
                        div().relative().flex_1().h(px(32.0)).children(
                            row.segments
                                .iter()
                                .filter(|segment| {
                                    segment.start_offset_ms.is_some()
                                        && (!matches!(&segment.kind, SegmentKind::GateWait)
                                            || segment.duration_ms != Some(0))
                                })
                                .map(|segment| segment_view(segment, max_elapsed, cx)),
                        ),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_shrink_0()
                            .child(duration_or_unavailable(row.elapsed_ms)),
                    ),
            );
        if row
            .segments
            .iter()
            .any(|segment| segment.start_offset_ms.is_none())
        {
            content = content.child(labels::LEGEND_UNAVAILABLE);
        }
        content = content.child(
            div().flex().flex_wrap().gap_2().children(
                row.segments
                    .iter()
                    .filter(|segment| !matches!(&segment.kind, SegmentKind::GateWait) || segment.duration_ms != Some(0))
                    .map(|segment| {
                        let duration = duration_or_unavailable(segment.duration_ms);
                        match &segment.kind {
                            SegmentKind::Flow => labels::segment_label(&segment.name, &duration),
                            SegmentKind::GateWait => labels::segment_label(labels::LEGEND_GATE_WAIT, &duration),
                            SegmentKind::Unavailable => labels::LEGEND_UNAVAILABLE.to_owned(),
                        }
                    }),
            ),
        );
        if row.partial {
            content = content.child(labels::PARTIAL);
        }
        if row.overlap {
            content = content.child(labels::OVERLAP_PARTIAL);
        }
        if row.origin.is_none() || row.elapsed_ms.is_none() {
            content = content.child(labels::UNTIMED);
        }
        if selected {
            content = content.child(labels::breakdown(
                &duration_or_unavailable(row.flows_ms),
                &duration_or_unavailable(row.gates_ms),
                &duration_or_unavailable(row.elapsed_ms),
            ));
        }
        content.into_any_element()
    }
}

fn duration_or_unavailable(value: Option<i64>) -> String {
    value.map_or_else(|| labels::UNAVAILABLE.to_owned(), labels::duration)
}

fn segment_view(segment: &Segment, max_elapsed: i64, cx: &mut Context<ReportsPage>) -> AnyElement {
    let denominator = max_elapsed.max(1) as f32;
    let start = (segment.start_offset_ms.unwrap_or(0).max(0) as f32 / denominator).clamp(0.0, 1.0);
    let width = (segment.duration_ms.unwrap_or(0).max(0) as f32 / denominator).clamp(0.0, 1.0 - start);
    let label = match &segment.kind {
        SegmentKind::Flow => labels::segment_label(&segment.name, &duration_or_unavailable(segment.duration_ms)),
        SegmentKind::GateWait => labels::LEGEND_GATE_WAIT.to_owned(),
        SegmentKind::Unavailable => labels::LEGEND_UNAVAILABLE.to_owned(),
    };
    let mut bar = div()
        .absolute()
        .left(relative(start))
        .h_full()
        .overflow_hidden()
        .w(relative(width))
        .min_w(px(3.0))
        .child(label)
        .children(matches!(&segment.kind, SegmentKind::GateWait).then(|| duration_or_unavailable(segment.duration_ms)));
    bar = segment_shape(bar, &segment.kind, cx);
    bar.into_any_element()
}

fn legend_item(kind: SegmentKind, label: &'static str, cx: &mut Context<ReportsPage>) -> AnyElement {
    let swatch = segment_shape(div().relative().size(px(14.0)).overflow_hidden(), &kind, cx);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(swatch)
        .child(label)
        .into_any_element()
}

fn segment_shape(bar: gpui::Div, kind: &SegmentKind, cx: &mut Context<ReportsPage>) -> gpui::Div {
    match kind {
        SegmentKind::Flow => bar.bg(cx.theme().muted_foreground),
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
