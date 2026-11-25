use std::path::PathBuf;

use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, Window, div, img, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, button::ButtonVariants as _};
use tokio::sync::broadcast;

use hades::user::{Bill, BillNumber, GetUserStateInput, UserBroadcast, UserState, dispatch_get_user_state};
use hades::utils::events::YachBroadcast;
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::bill_art_path, crate::labels::profile as labels,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlbumSlot {
    Bill01,
    Bill02s,
    Bill02r,
    Bill02c,
    Workshop(usize),
    Bill04,
}

const ALBUM: [AlbumSlot; 10] = [
    AlbumSlot::Bill01,
    AlbumSlot::Bill02s,
    AlbumSlot::Bill02r,
    AlbumSlot::Bill02c,
    AlbumSlot::Workshop(0),
    AlbumSlot::Workshop(1),
    AlbumSlot::Workshop(2),
    AlbumSlot::Workshop(3),
    AlbumSlot::Workshop(4),
    AlbumSlot::Bill04,
];

impl AlbumSlot {
    fn number(self) -> &'static str {
        match self {
            Self::Bill01 => labels::ALBUM_LABELS[0],
            Self::Bill02s => labels::ALBUM_LABELS[1],
            Self::Bill02r => labels::ALBUM_LABELS[2],
            Self::Bill02c => labels::ALBUM_LABELS[3],
            Self::Workshop(index) => labels::ALBUM_LABELS[4 + index],
            Self::Bill04 => labels::ALBUM_LABELS[9],
        }
    }

    fn bill_number(self) -> Option<BillNumber> {
        match self {
            Self::Bill01 => Some(BillNumber::Bill01),
            Self::Bill02s => Some(BillNumber::Bill02s),
            Self::Bill02r => Some(BillNumber::Bill02r),
            Self::Bill02c => Some(BillNumber::Bill02c),
            Self::Workshop(0) => Some(BillNumber::Bill03Stages),
            Self::Workshop(1) => Some(BillNumber::Bill03Routines),
            Self::Workshop(2) => Some(BillNumber::Bill03Publication),
            Self::Workshop(3) => Some(BillNumber::Bill03Context),
            Self::Workshop(4) => Some(BillNumber::Bill03Terrain),
            Self::Workshop(_) | Self::Bill04 => None,
        }
    }
}

#[derive(Clone)]
enum LoadState {
    Loading,
    Failed,
    Ready(Box<UserState>),
}

#[derive(Clone, Copy)]
enum RowGroup {
    First,
    Second,
    Workshop,
    Last,
}

pub(crate) enum AllBillsEvent {
    DismissRequested,
}

/// Retained right-side album of earned and future Bills.
pub(crate) struct AllBills {
    domains: DomainServices,
    state: LoadState,
    generation: u64,
    selected: Option<AlbumSlot>,
    focus: FocusHandle,
    _watch: Task<()>,
}

impl EventEmitter<AllBillsEvent> for AllBills {}

impl AllBills {
    pub(crate) fn new(domains: DomainServices, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut receiver = domains.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                match receiver.recv().await {
                    Ok(YachBroadcast::User(UserBroadcast::StateChanged | UserBroadcast::UnlockChanged { .. }))
                    | Err(broadcast::error::RecvError::Lagged(_)) => {
                        if weak.update(cx, |view, cx| view.refresh(cx)).is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let mut view = Self {
            domains,
            state: LoadState::Loading,
            generation: 0,
            selected: None,
            focus: cx.focus_handle(),
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = LoadState::Loading;
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_get_user_state(&requests, GetUserStateInput {}).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) => {
                        view.selected = Self::latest_slot(&output.state);
                        view.state = LoadState::Ready(Box::new(output.state));
                    }
                    _ => view.state = LoadState::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn latest_slot(state: &UserState) -> Option<AlbumSlot> {
        state
            .bills
            .iter()
            .enumerate()
            .filter_map(|(index, bill)| {
                ALBUM
                    .iter()
                    .position(|slot| slot.bill_number() == Some(bill.number))
                    .map(|slot| (bill.earned_at, index, ALBUM[slot]))
            })
            .max_by_key(|(earned_at, index, _)| (*earned_at, *index))
            .map(|(_, _, slot)| slot)
    }

    fn bill_for(slot: AlbumSlot, state: &UserState) -> Option<&Bill> {
        let number = slot.bill_number()?;
        state.bills.iter().find(|bill| bill.number == number)
    }

    fn earned_count(state: &UserState) -> usize {
        ALBUM
            .iter()
            .filter(|slot| Self::bill_for(**slot, state).is_some())
            .count()
    }

    fn stamp(
        &self,
        slot: AlbumSlot,
        bill: Option<&Bill>,
        selected: bool,
        large: bool,
        size: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let position = ALBUM
            .iter()
            .position(|candidate| *candidate == slot)
            .unwrap_or(0);
        let mut stamp = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w(px(size))
            .h(px(size * 0.78))
            .border_2()
            .border_dashed()
            .border_color(if selected { cx.theme().accent } else { cx.theme().border });
        if let Some(bill) = bill {
            let art: PathBuf = bill_art_path(bill.scene());
            stamp = stamp
                .relative()
                .bg(cx.theme().foreground)
                .p(px(3.0))
                .child(img(art).w_full().h_full().object_fit(ObjectFit::Cover))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_between()
                        .children((0..10).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_between()
                        .children((0..10).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .children((0..8).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .children((0..8).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
                );
        } else {
            stamp = stamp.border_dashed().child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(slot.number()),
            );
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(size))
            .child(
                Button::new(("all-bills-slot", position + if large { ALBUM.len() } else { 0 }))
                    .ghost()
                    .p_0()
                    .w(px(size))
                    .h(px(size * 0.78))
                    .accessibility_label(labels::album_stamp_accessible(
                        slot.number(),
                        position + 1,
                        bill.is_some(),
                        selected,
                    ))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected = Some(slot);
                        cx.notify();
                    }))
                    .child(stamp),
            )
            .children(bill.filter(|_| !large).map(|bill| {
                div()
                    .text_center()
                    .pt_1()
                    .text_size(px(14.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::earned_date(bill.earned_at))
            }))
            .into_any_element()
    }

    fn lead(&self, state: &UserState, size: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(slot) = self.selected else {
            return div().child(labels::NO_BILLS_EARNED).into_any_element();
        };
        let Some(bill) = Self::bill_for(slot, state) else {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .child(self.stamp(slot, None, true, true, size, cx))
                .into_any_element();
        };
        div()
            .flex()
            .items_center()
            .gap_6()
            .pb_6()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(self.stamp(slot, Some(bill), true, true, size, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .pl_6()
                    .child(theme::section_heading(labels::bill_reason(&bill.reason).to_owned()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .size(px(28.0))
                                    .rounded_full()
                                    .bg(cx.theme().accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(labels::SONYA_AVATAR),
                            )
                            .child(labels::SONYA),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::earned_date(bill.earned_at)),
                    ),
            )
            .into_any_element()
    }

    fn album_row(group: RowGroup) -> &'static [AlbumSlot] {
        match group {
            RowGroup::First => &ALBUM[0..1],
            RowGroup::Second => &ALBUM[1..4],
            RowGroup::Workshop => &ALBUM[4..9],
            RowGroup::Last => &ALBUM[9..10],
        }
    }
}

impl Render for AllBills {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (window.bounds().size.width.as_f32() * 0.5)
            .clamp(640.0, 850.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        let stamp_size = ((width - 160.0) / 5.0).clamp(48.0, 120.0);
        let lead_size = ((width - 112.0) * 0.54).clamp(100.0, 320.0);
        let (count, body) = match &self.state {
            LoadState::Loading => (
                labels::album_count(0),
                div().child(labels::ALL_BILLS_LOADING).into_any_element(),
            ),
            LoadState::Failed => (
                labels::album_count(0),
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .child(labels::ALL_BILLS_READ_FAILED)
                    .child(
                        Button::new("all-bills-retry")
                            .label(labels::RETRY)
                            .ghost()
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    )
                    .into_any_element(),
            ),
            LoadState::Ready(state) => {
                let count = labels::album_count(Self::earned_count(state));
                let lead = if Self::earned_count(state) == 0 {
                    div().child(labels::NO_BILLS_EARNED).into_any_element()
                } else {
                    self.lead(state, lead_size, cx)
                };
                let rows = [RowGroup::First, RowGroup::Second, RowGroup::Workshop, RowGroup::Last]
                    .into_iter()
                    .map(|group| {
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .py_4()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .w(px(28.0))
                                    .child(theme::section_heading(Self::album_row(group)[0].number())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(Self::album_row(group).iter().map(|slot| {
                                        let bill = Self::bill_for(*slot, state);
                                        self.stamp(*slot, bill, self.selected == Some(*slot), false, stamp_size, cx)
                                    })),
                            )
                    })
                    .collect::<Vec<_>>();
                (
                    count,
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(lead)
                        .children(rows)
                        .into_any_element(),
                )
            }
        };
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("all-bills-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AllBillsEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .p_8()
                    .track_focus(&self.focus)
                    .id("all-bills-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .pb_3()
                            .child(theme::page_heading(labels::ALL_BILLS_TITLE))
                            .child(div().text_color(cx.theme().muted_foreground).child(count))
                            .child(div().flex_1())
                            .child(
                                Button::new("all-bills-close")
                                    .icon(IconName::Close)
                                    .accessibility_label(labels::ALL_BILLS_CLOSE)
                                    .ghost()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AllBillsEvent::DismissRequested))),
                            ),
                    )
                    .child(
                        div()
                            .id("all-bills-body")
                            .mt_4()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    ),
            )
    }
}
