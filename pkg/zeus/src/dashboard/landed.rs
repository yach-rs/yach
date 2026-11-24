use std::{cmp::Reverse, sync::Arc};

use chrono::{DateTime, Days, Local, TimeZone as _, Timelike as _};
use gpui::{
    App, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};

use hades::project::{
    ExecutionDisposition, ListExecutionRecordsInput, ProjectExecutionRecord, dispatch_list_execution_records,
};
use hades::ticket::{CloseReason, SequenceDefinition, TicketReadView, TicketState};
use {super::page::Dashboard, super::page::DashboardEvent, crate::components::marks::MarkState};
use {crate::application::ticket_heading, crate::components::Button, crate::labels::dashboard as labels};

struct LandedItem<'a> {
    view: &'a TicketReadView,
    landed_at: Option<i64>,
    axis_position: Option<f32>,
}

/// Compose recent landings from terminal execution evidence, without guessing missing times.
fn landed_items<'a>(
    views: impl Iterator<Item = &'a TicketReadView>,
    records: &[ProjectExecutionRecord],
    now: DateTime<Local>,
) -> Vec<LandedItem<'a>> {
    let today = now.date_naive();
    let mut items = Vec::new();
    for view in views {
        let publication = match view.ticket.state {
            TicketState::Closed {
                reason: CloseReason::Completed,
            } => false,
            TicketState::Closed {
                reason: CloseReason::Published,
            } => true,
            _ => continue,
        };
        let terminal = view
            .ticket
            .entries
            .iter()
            .rev()
            .find(|entry| matches!(entry.definition, SequenceDefinition::Publication { .. }) == publication);
        let landed_at = terminal
            .and_then(|entry| entry.execution_id)
            .and_then(|execution| {
                records.iter().find(|record| {
                    record.execution_id == execution
                        && record.complete
                        && matches!(record.disposition, Some(ExecutionDisposition::Accepted))
                })
            })
            .and_then(|record| record.landed_at)
            .filter(|time| Local.timestamp_millis_opt(*time).single().is_some());
        let position = landed_at
            .and_then(|time| Local.timestamp_millis_opt(time).single())
            .and_then(|at| {
                let days = today.signed_duration_since(at.date_naive()).num_days();
                if !(0..=6).contains(&days) || at > now {
                    return None;
                }
                let seconds =
                    at.time().num_seconds_from_midnight() as f32 + at.timestamp_subsec_millis() as f32 / 1000.0;
                Some(((6 - days) as f32 + seconds / 86400.0) / 7.0)
            });
        if landed_at.is_some() && position.is_none() {
            continue;
        }
        items.push(LandedItem {
            view,
            landed_at,
            axis_position: position,
        });
    }
    items.sort_by_key(|item| Reverse(item.landed_at));
    items
}

fn landing_axis(items: &[LandedItem<'_>], now: DateTime<Local>, cx: &App) -> Div {
    let mut axis = div()
        .relative()
        .w_full()
        .h(px(34.0))
        .mt(px(10.0))
        .border_b_1()
        .border_color(cx.theme().border);
    for index in 0..7 {
        let left = relative(index as f32 / 7.0);
        let label = if index == 6 {
            labels::TODAY.to_owned()
        } else {
            now.date_naive()
                .checked_sub_days(Days::new(6 - index as u64))
                .and_then(|day| day.and_hms_opt(12, 0, 0))
                .and_then(|day| Local.from_local_datetime(&day).single())
                .map(|day| labels::landing_axis_day(day.timestamp_millis()))
                .unwrap_or_else(|| labels::LANDING_TIME_UNAVAILABLE.to_owned())
        };
        axis = axis
            .child(
                div()
                    .absolute()
                    .left(left)
                    .bottom(px(-5.0))
                    .w(px(1.0))
                    .h(px(9.0))
                    .bg(cx.theme().border),
            )
            .child(
                div()
                    .absolute()
                    .left(left)
                    .top(px(0.0))
                    .pl(px(6.0))
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            );
    }
    for item in items {
        if let Some(position) = item.axis_position {
            axis = axis.child(
                div()
                    .absolute()
                    .left(relative(position))
                    .bottom(px(-5.0))
                    .ml(px(-5.0))
                    .child(MarkState::Landed.mark(cx).size(px(10.0)).rounded_full()),
            );
        }
    }
    axis
}

impl Dashboard {
    pub(crate) fn recently_landed_slot(&self, cx: &mut Context<Self>) -> Div {
        if !matches!(self.projects, Some(Ok(_))) {
            return div();
        }
        let Some(project) = self.selected_project.as_ref() else {
            return div();
        };
        let Some(tickets) = self.tickets.as_ref() else {
            return div();
        };
        let mut section = div()
            .flex()
            .flex_col()
            .mt(px(24.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .mb(px(6.0))
                    .child(ticket_heading(labels::RECENTLY_LANDED))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::LAST_SEVEN_DAYS),
                    ),
            )
            .child(div().h(px(1.0)).bg(cx.theme().border));
        let Some((_, result)) = self
            .landing_records
            .as_ref()
            .filter(|(id, _)| id == project)
        else {
            return section;
        };
        let Ok(records) = result else {
            return section.child(
                div()
                    .py(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::FIGURE_UNAVAILABLE),
            );
        };
        let now = Local::now();
        let items = landed_items(
            tickets
                .iter()
                .map(|row| &row.view)
                .filter(|view| &view.ticket.project_id == project),
            records,
            now,
        );
        section = section.child(landing_axis(&items, now, cx));
        if items.is_empty() {
            section = section.child(
                div()
                    .py(px(12.0))
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::RECENTLY_LANDED_EMPTY),
            );
        }
        for item in items {
            section = section.child(self.landed_line(&item, cx));
        }
        section
    }

    fn landed_line(&self, item: &LandedItem<'_>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = item.view.ticket.id.clone();
        let open = id.clone();
        let page = id.clone();
        let time = item
            .landed_at
            .map(labels::landing_time)
            .unwrap_or_else(|| labels::LANDING_TIME_UNAVAILABLE.to_owned());
        let name = labels::mark_accessible_name(
            &item.view.project_name,
            &item.view.ticket.title,
            "",
            labels::STATE_COMPLETED,
        );
        let tip = name.clone();
        div()
            .id(ElementId::NamedChild(
                Arc::new(id.0.clone().into()),
                "landed-row".into(),
            ))
            .flex()
            .items_center()
            .gap(px(14.0))
            .h(px(42.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DashboardEvent::OpenTicket(open.clone()))))
            .child(
                MarkState::Landed
                    .mark(cx)
                    .id(ElementId::NamedChild(
                        Arc::new(id.0.clone().into()),
                        "landed-dot".into(),
                    ))
                    .focusable()
                    .tab_stop(true)
                    .aria_label(name)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .size(px(8.0))
                    .rounded_full()
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .w(px(230.0))
                    .min_w_0()
                    .truncate()
                    .child(item.view.ticket.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(time),
            )
            .child(
                div()
                    .w(px(112.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(id.0.clone().into()),
                            "landed-open-page".into(),
                        ))
                        .outline()
                        .label(labels::OPEN_TICKET)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DashboardEvent::OpenTicketPage(page.clone()));
                        })),
                    ),
            )
    }

    pub(crate) fn refresh_landings(&mut self, cx: &mut Context<Self>) {
        self.landing_generation = self.landing_generation.wrapping_add(1);
        if self.landing_loading {
            self.landing_dirty = true;
            return;
        }
        let (Some(domains), Some(project)) = (self.domains.clone(), self.selected_project.clone()) else {
            self.landing_records = None;
            return;
        };
        self.landing_loading = true;
        self.landing_dirty = false;
        let generation = self.landing_generation;
        let requests = domains.requests.clone();
        let project_id = project.0.clone();
        let task = domains.runtime.spawn(async move {
            let result = dispatch_list_execution_records(&requests, ListExecutionRecordsInput { project_id })
                .await
                .map_err(|_| ())?;
            if result.truncated || !result.unavailable_peers.is_empty() {
                return Err(());
            }
            Ok(result.records)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |this, cx| {
                this.landing_loading = false;
                if this.landing_generation == generation && this.selected_project.as_ref() == Some(&project) {
                    this.landing_records = Some((project, result));
                }
                if this.landing_dirty {
                    this.refresh_landings(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
