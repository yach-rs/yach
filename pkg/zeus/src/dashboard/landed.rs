use std::{cmp::Reverse, sync::Arc};

use chrono::{DateTime, Days, Local, TimeZone as _, Timelike as _};
use gpui::{
    App, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};

use hades::ticket::{CloseReason, TicketReadView, TicketState};
use {super::page::Dashboard, super::page::DashboardEvent, crate::components::marks::MarkState};
use {crate::application::ticket_heading, crate::components::Button, crate::labels::dashboard as labels};

struct LandedItem<'a> {
    view: &'a TicketReadView,
    landed_at: Option<i64>,
    axis_position: Option<f32>,
}

/// Compose recent landings, each dated by when its ticket closed.
fn landed_items<'a>(views: impl Iterator<Item = &'a TicketReadView>, now: DateTime<Local>) -> Vec<LandedItem<'a>> {
    let today = now.date_naive();
    let mut items = Vec::new();
    for view in views {
        if !matches!(
            view.ticket.state,
            TicketState::Closed {
                reason: CloseReason::Completed | CloseReason::Published,
            }
        ) {
            continue;
        }
        let landed_at = view
            .ticket
            .closed_at
            .and_then(|seconds| seconds.checked_mul(1000))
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

fn landing_axis(items: &[LandedItem<'_>], now: DateTime<Local>, width: f32, cx: &App) -> Div {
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
    let mut positions: Vec<_> = items.iter().filter_map(|item| item.axis_position).collect();
    positions.sort_by(f32::total_cmp);
    let mut marks = positions.into_iter().peekable();
    while let Some(position) = marks.next() {
        let mut count = 1;
        let mut last = position;
        while let Some(&near) = marks
            .peek()
            .filter(|&&near| near == last || (width > 0.0 && (near - last) * width <= 24.0))
        {
            last = near;
            marks.next();
            count += 1;
        }
        let mut mark = div()
            .absolute()
            .left(relative(position))
            .bottom(px(-5.0))
            .ml(px(-5.0))
            .child(MarkState::Landed.mark(cx).size(px(10.0)).rounded_full());
        if count > 1 {
            mark = mark.child(
                div()
                    .absolute()
                    .bottom(px(10.0))
                    .left_0()
                    .whitespace_nowrap()
                    .text_size(px(10.0))
                    .child(labels::landing_count(count)),
            );
        }
        axis = axis.child(mark);
    }
    axis.mb(px(16.0))
}

impl Dashboard {
    pub(super) fn compact_empty_agent_groups(&self) -> bool {
        self.is_agent_dashboard()
            && !self.order_read_failed
            && self
                .tickets
                .as_ref()
                .zip(self.selected_project.as_ref())
                .is_some_and(|(tickets, project)| {
                    let views = || {
                        tickets
                            .iter()
                            .map(|row| &row.view)
                            .filter(|view| &view.ticket.project_id == project)
                    };
                    !views()
                        .any(|view| matches!(view.ticket.state, TicketState::Active | TicketState::Cancelling { .. }))
                        && landed_items(views(), Local::now()).is_empty()
                })
    }

    pub(super) fn recently_landed_slot(&self, compact_empty: bool, cx: &mut Context<Self>) -> Div {
        if !matches!(self.projects, Some(Ok(_))) {
            return div();
        }
        let Some(project) = self.selected_project.as_ref() else {
            return div();
        };
        let Some(tickets) = self.tickets.as_ref() else {
            return div();
        };
        if compact_empty {
            return div()
                .pt(px(4.0))
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(labels::RECENTLY_LANDED_EMPTY);
        }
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
        let now = Local::now();
        let items = landed_items(
            tickets
                .iter()
                .map(|row| &row.view)
                .filter(|view| &view.ticket.project_id == project),
            now,
        );
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |dashboard, cx| {
                        if dashboard.landing_axis_width != width {
                            dashboard.landing_axis_width = width;
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        section = section
            .child(measure)
            .child(landing_axis(&items, now, self.landing_axis_width, cx));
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
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.view.ticket.title.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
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
}
