use std::path::PathBuf;

use gpui::{
    Context, IntoElement, ObjectFit, ParentElement as _, Render, Styled as _, StyledImage as _, Subscription, Window,
    div, img, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use hades::user::{Bill, BillNumber, UserState};
use hermes::UserUnit;
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::bill_art_path, crate::components::project_store::ProjectStore, crate::labels::profile as labels,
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

const ALBUM: [AlbumSlot; 8] = [
    AlbumSlot::Bill01,
    AlbumSlot::Bill02s,
    AlbumSlot::Bill02r,
    AlbumSlot::Bill02c,
    AlbumSlot::Workshop(0),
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

/// The album of earned and future Bills, shown as a view inside Myself.
pub(crate) struct AllBills {
    domains: DomainServices,
    state: LoadState,
    selected: Option<AlbumSlot>,
    _watch: Option<Subscription>,
}

impl AllBills {
    pub(crate) fn new(domains: DomainServices, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = ProjectStore::watch_user(UserUnit::State, cx, |view: &mut Self, cx| view.sync(cx));
        let mut view = Self {
            domains,
            state: LoadState::Loading,
            selected: None,
            _watch: watch,
        };
        view.sync(cx);
        view
    }

    /// Takes the profile the store holds now; the store announces each change.
    fn sync(&mut self, cx: &mut Context<Self>) {
        match self.domains.store.user_state() {
            None => self.state = LoadState::Loading,
            Some(Ok(state)) => {
                if self
                    .selected
                    .is_none_or(|slot| Self::bill_for(slot, &state).is_none())
                {
                    self.selected = Self::latest_slot(&state);
                }
                self.state = LoadState::Ready(Box::new(state.as_ref().clone()));
            }
            Some(Err(())) => self.state = LoadState::Failed,
        }
        cx.notify();
    }

    /// Asks the store to read the profile again, after a failed read.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.state = LoadState::Loading;
        self.domains.store.refresh_user(UserUnit::State);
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
            .flex_col()
            .items_start()
            .gap_4()
            .child(self.stamp(slot, Some(bill), true, true, size, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(size))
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
            RowGroup::Workshop => &ALBUM[4..7],
            RowGroup::Last => &ALBUM[7..8],
        }
    }
}

impl Render for AllBills {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Inside Myself the album fills the overlay's content width: the lead Bill left, the rows right.
        let width = (window.bounds().size.width.as_f32() - 96.0).max(320.0);
        let lead_size = (width * 0.38).clamp(200.0, 480.0);
        let stamp_size = ((width - lead_size - 140.0) / 4.0).clamp(56.0, 140.0);
        let (count, body) = match &self.state {
            LoadState::Loading => (
                None,
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::ALL_BILLS_LOADING)
                    .into_any_element(),
            ),
            LoadState::Failed => (
                None,
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::ALL_BILLS_READ_FAILED),
                    )
                    .child(
                        Button::new("all-bills-retry")
                            .label(labels::RETRY)
                            .outline()
                            .on_click(cx.listener(|view, _, _, cx| view.retry(cx))),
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
                    Some(count),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap(px(32.0))
                        .child(lead)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(320.0))
                                .border_l_1()
                                .border_color(cx.theme().border)
                                .pl(px(24.0))
                                .children(rows),
                        )
                        .into_any_element(),
                )
            }
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .pb_3()
                    .child(theme::page_heading(labels::ALL_BILLS_TITLE))
                    .children(count.map(|count| div().text_color(cx.theme().muted_foreground).child(count))),
            )
            .child(div().mt(px(24.0)).child(body))
    }
}
