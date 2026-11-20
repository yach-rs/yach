use gpui::prelude::FluentBuilder as _;
use gpui::{App, Context, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::ButtonVariants as _};

use super::page::{TicketPage, TicketPageEvent};
use crate::application_ui::{
    components::Button,
    labels::{project_view as project_labels, tickets_ui as labels},
    theme,
};

/// Gives each full-page toolbar the same rule and alignment boundary.
pub(super) fn toolbar_row<Content: IntoElement>(content: Content, cx: &App) -> impl IntoElement + use<Content> {
    div()
        .w_full()
        .flex()
        .items_center()
        .pb_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(content)
}

/// Places a page title and its navigation tabs on the same ruled row.
pub(super) fn title_tabs<Title: IntoElement, Tabs: IntoElement>(
    title: Title,
    tabs: Tabs,
    cx: &App,
) -> impl IntoElement + use<Title, Tabs> {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_6()
        .pb_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(title)
        .child(tabs)
}

/// Pins the shared Sonya input chrome to the bottom edge of a full page.
pub(super) fn sonya_bar<Content: IntoElement>(content: Content, cx: &App) -> impl IntoElement + use<Content> {
    let accent = cx.theme().primary;
    div()
        .w_full()
        .mt_auto()
        .pt_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .size(px(28.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(accent)
                        .text_color(accent)
                        .child(project_labels::SONYA_BAR_MARK),
                )
                .child(project_labels::SONYA_BAR_IDENTITY)
                .child(div().flex_1().child(content)),
        )
}

/// Navigation actions without an implementation remain visibly unavailable.
pub(super) fn toolbar(
    cx: &mut Context<TicketPage>,
    project_name: Option<String>,
    ticket_title: Option<String>,
    workshop_visible: bool,
) -> impl IntoElement + use<> {
    let name = project_name.unwrap_or_else(|| labels::PROJECT.to_string());
    let context = div()
        .flex()
        .items_center()
        .gap_3()
        .child(theme::page_heading(name.clone()))
        .child(labels::PROJECTS)
        .child(name.clone())
        .children(ticket_title.map(|title| labels::crumb(&title)));
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_3()
        .child(
            Button::new("ticket-dashboard")
                .label(labels::DASHBOARD)
                .link()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::Dashboard))),
        )
        .child(div().h_6().border_l_1().border_color(cx.theme().border))
        .child(context)
        .child(div().flex_1())
        .child(
            Button::new("ticket-workshop")
                .label(labels::WORKSHOP)
                .disabled(!workshop_visible)
                .when(!workshop_visible, |button| {
                    button.tooltip(crate::application_ui::labels::workshop::WORKSHOP_LOCKED)
                })
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::OpenWorkshop { room: None }))),
        )
        .child(
            Button::new("ticket-start")
                .icon(play_icon())
                .label(labels::JUST_DO_IT)
                .primary()
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some(ticket) = page.ticket() {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            crate::application_ui::commands::just_do_it::ID,
                            crate::application_ui::commands::CommandContext::Project(ticket.project_id),
                        ));
                    }
                })),
        )
        .child(
            Button::new("ticket-commands")
                .label(labels::COMMANDS)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::Commands))),
        )
}

#[derive(Clone, Copy)]
pub(super) enum TabIcon {
    Now,
    Flows,
    River,
    Context,
    Terrain,
    Manage,
}

/// Phosphor regular tab glyphs are supplied inline because Kit bundles Lucide only.
pub(super) fn tab_icon(icon: TabIcon, enabled: bool, cx: &App) -> Icon {
    let color = if enabled {
        cx.theme().foreground
    } else {
        cx.theme().muted_foreground
    };
    let data = match icon {
        TabIcon::Now => FILE_TEXT,
        TabIcon::Flows => FLOW_ARROW,
        TabIcon::River => WAVES,
        TabIcon::Context => STACK,
        TabIcon::Terrain => MOUNTAINS,
        TabIcon::Manage => SLIDERS_HORIZONTAL,
    };
    Icon::default()
        .data(data)
        .with_size(px(20.0))
        .text_color(color)
}

/// Button icons take the button's own text colour.
pub(super) fn play_icon() -> Icon {
    Icon::default().data(PLAY).with_size(px(16.0))
}

pub(super) fn send_icon() -> Icon {
    Icon::default().data(PAPER_PLANE).with_size(px(16.0))
}

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
const FILE_TEXT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM160,51.31,188.69,80H160ZM200,216H56V40h88V88a8,8,0,0,0,8,8h48V216Zm-32-80a8,8,0,0,1-8,8H96a8,8,0,0,1,0-16h64A8,8,0,0,1,168,136Zm0,32a8,8,0,0,1-8,8H96a8,8,0,0,1,0-16h64A8,8,0,0,1,168,168Z"/></svg>"#;
const FLOW_ARROW: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M245.66,74.34l-32-32a8,8,0,0,0-11.32,11.32L220.69,72H208c-49.33,0-61.05,28.12-71.38,52.92-9.38,22.51-16.92,40.59-49.48,42.84a40,40,0,1,0,.1,16c43.26-2.65,54.34-29.15,64.14-52.69C161.41,107,169.33,88,208,88h12.69l-18.35,18.34a8,8,0,0,0,11.32,11.32l32-32A8,8,0,0,0,245.66,74.34ZM48,200a24,24,0,1,1,24-24A24,24,0,0,1,48,200Z"/></svg>"#;
const WAVES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M222.16,177.25a8,8,0,0,1-1,11.25c-17.36,14.39-32.86,19.5-47,19.5-18.58,0-34.82-8.82-49.93-17-25.35-13.76-47.24-25.64-79.07.74a8,8,0,1,1-10.22-12.31c40.17-33.28,70.32-16.92,96.93-2.48,25.35,13.75,47.24,25.63,79.07-.74A8,8,0,0,1,222.16,177.25Zm-11.27-57c-31.83,26.38-53.72,14.5-79.07.74-26.61-14.43-56.76-30.79-96.93,2.49a8,8,0,0,0,10.22,12.31c31.83-26.38,53.72-14.5,79.07-.74,15.11,8.19,31.35,17,49.93,17,14.14,0,29.64-5.11,47-19.5a8,8,0,1,0-10.22-12.31ZM45.11,79.8c31.83-26.37,53.72-14.49,79.07-.74,15.11,8.2,31.35,17,49.93,17,14.14,0,29.64-5.12,47-19.5a8,8,0,1,0-10.22-12.31c-31.83,26.38-53.72,14.5-79.07.74C105.21,50.58,75.06,34.22,34.89,67.5A8,8,0,1,0,45.11,79.8Z"/></svg>"#;
const STACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M230.91,172A8,8,0,0,1,228,182.91l-96,56a8,8,0,0,1-8.06,0l-96-56A8,8,0,0,1,36,169.09l92,53.65,92-53.65A8,8,0,0,1,230.91,172ZM220,121.09l-92,53.65L36,121.09A8,8,0,0,0,28,134.91l96,56a8,8,0,0,0,8.06,0l96-56A8,8,0,1,0,220,121.09ZM24,80a8,8,0,0,1,4-6.91l96-56a8,8,0,0,1,8.06,0l96,56a8,8,0,0,1,0,13.82l-96,56a8,8,0,0,1-8.06,0l-96-56A8,8,0,0,1,24,80Zm23.88,0L128,126.74,208.12,80,128,33.26Z"/></svg>"#;
const MOUNTAINS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M164,80a28,28,0,1,0-28-28A28,28,0,0,0,164,80Zm0-40a12,12,0,1,1-12,12A12,12,0,0,1,164,40Zm90.88,155.92-54.56-92.08A15.87,15.87,0,0,0,186.55,96h0a15.85,15.85,0,0,0-13.76,7.84L146.63,148l-44.84-76.1a16,16,0,0,0-27.58,0L1.11,195.94A8,8,0,0,0,8,208H248a8,8,0,0,0,6.88-12.08ZM88,80l23.57,40H64.43ZM22,192l33-56h66l18.74,31.8,0,0L154,192Zm150.57,0-16.66-28.28L186.55,112,234,192Z"/></svg>"#;
const SLIDERS_HORIZONTAL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M40,88H73a32,32,0,0,0,62,0h81a8,8,0,0,0,0-16H135a32,32,0,0,0-62,0H40a8,8,0,0,0,0,16Zm64-24A16,16,0,1,1,88,80,16,16,0,0,1,104,64ZM216,168H199a32,32,0,0,0-62,0H40a8,8,0,0,0,0,16h97a32,32,0,0,0,62,0h17a8,8,0,0,0,0-16Zm-48,24a16,16,0,1,1,16-16A16,16,0,0,1,168,192Z"/></svg>"#;
const PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M232.4,114.49,88.32,26.35a16,16,0,0,0-16.2-.3A15.86,15.86,0,0,0,64,39.87V216.13A15.94,15.94,0,0,0,80,232a16.07,16.07,0,0,0,8.36-2.35L232.4,141.51a15.81,15.81,0,0,0,0-27ZM80,215.94V40l143.83,88Z"/></svg>"#;
const PAPER_PLANE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M227.32,28.68a16,16,0,0,0-15.66-4.08l-.15,0L19.57,82.84a16,16,0,0,0-2.49,29.8L102,154l41.3,84.87A15.86,15.86,0,0,0,157.74,248q.69,0,1.38-.06a15.88,15.88,0,0,0,14-11.51l58.2-191.94c0-.05,0-.1,0-.15A16,16,0,0,0,227.32,28.68ZM157.83,231.85l-.05.14,0-.07-40.06-82.3,48-48a8,8,0,0,0-11.31-11.31l-48,48L24.08,98.25l-.07,0,.14,0L216,40Z"/></svg>"#;
