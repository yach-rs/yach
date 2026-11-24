use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Stateful,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};

use crate::components::layout::page_header;
use crate::components::masthead::Masthead;
use {
    crate::components::Destination, crate::components::nav_button, crate::labels::project_view as project_labels,
    crate::labels::tickets_ui as labels,
};
use {crate::ticket::page::TicketPage, crate::ticket::page::TicketPageEvent};

/// Gives each full-page toolbar the shared page header's height, rule and spacing.
pub(crate) fn toolbar_row<Content: IntoElement>(content: Content, cx: &App) -> impl IntoElement + use<Content> {
    page_header(content, cx)
}

/// Pins the shared Sonya input chrome to the bottom edge of a full page.
pub(crate) fn sonya_bar<Content: IntoElement>(content: Content, cx: &App) -> impl IntoElement + use<Content> {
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

/// A 1px vertical rule separating toolbar groups, as in Chat's info bar.
pub(crate) fn rule(cx: &App) -> impl IntoElement + use<> {
    div()
        .flex_none()
        .w(px(1.0))
        .h(px(20.0))
        .bg(cx.theme().border)
}

/// The bar's navigation icons, packed tight as Chat packs them.
pub(crate) fn nav_group(buttons: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .children(buttons)
}

/// The ticket page's one bar: dashboard and project icons, project identity | ticket title on the left; tabs | actions
/// (Continue in, Share) on the right, evenly spaced. Title, tabs and actions wait for the ticket.
pub(crate) fn toolbar(
    cx: &mut Context<TicketPage>,
    identity: Option<Entity<Masthead>>,
    title: Option<AnyElement>,
    tabs: Option<AnyElement>,
    actions: Option<AnyElement>,
) -> impl IntoElement + use<> {
    let title = title.map(|title| {
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_3()
            .child(rule(cx))
            .child(title)
    });
    // The last tab's own edge divides the tabs from the actions.
    let tabs = tabs.map(|tabs| div().h_full().flex().child(tabs));
    div()
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .gap_3()
        .child(nav_group([
            nav_button("ticket-dashboard", Destination::Dashboard, labels::DASHBOARD)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::Dashboard))),
            nav_button("ticket-project-page", Destination::Project, labels::PROJECT_PAGE).on_click(cx.listener(
                |page, _, _, cx| {
                    if let Some(ticket) = page.ticket() {
                        cx.emit(TicketPageEvent::NavigateProject(ticket.project_id));
                    }
                },
            )),
        ]))
        .child(rule(cx))
        .children(identity)
        .children(title)
        .child(div().flex_1())
        .children(tabs)
        .child(div().flex().items_center().gap_2().children(actions))
}

#[derive(Clone, Copy)]
pub(crate) enum TabIcon {
    Now,
    Changes,
    Context,
    Machines,
    Manage,
}

/// The tab `step` places from `current` among the selectable `tabs`, wrapping at either end; a current tab that
/// is not selectable starts from the edge. Ctrl+Tab and Ctrl+Shift+Tab use it on every page.
pub(crate) fn cycled<T: Clone + PartialEq>(tabs: &[T], current: Option<&T>, step: isize) -> Option<T> {
    let count = isize::try_from(tabs.len())
        .ok()
        .filter(|count| *count > 0)?;
    let index = match current.and_then(|current| tabs.iter().position(|tab| tab == current)) {
        Some(index) => isize::try_from(index).ok()? + step,
        None if step < 0 => count - 1,
        None => 0,
    };
    tabs.get(usize::try_from(index.rem_euclid(count)).ok()?)
        .cloned()
}

/// The shared tab row: Chat-style cells at full bar height, ruled on both outer edges; its children are `tab_segment`s.
pub(crate) fn tab_group(cx: &App) -> Div {
    div()
        .flex()
        .items_stretch()
        .h_full()
        .border_l_1()
        .border_color(cx.theme().border)
}

/// One tab. Its icon carries the tab's hue; the current tab takes Chat's tonal fill.
/// Phosphor glyphs are inline because Kit bundles Lucide only.
pub(crate) fn tab_segment(
    id: &'static str,
    label: &'static str,
    icon: TabIcon,
    enabled: bool,
    selected: bool,
    first: bool,
    cx: &App,
) -> Stateful<Div> {
    let data = match icon {
        TabIcon::Now => FILE_TEXT,
        TabIcon::Changes => FLOW_ARROW,
        TabIcon::Context => STACK,
        TabIcon::Machines => MOUNTAINS,
        TabIcon::Manage => SLIDERS_HORIZONTAL,
    };
    icon_segment(
        id,
        label,
        Icon::default().data(data),
        icon,
        enabled,
        selected,
        first,
        cx,
    )
}

/// A tab segment with any icon and semantic tab role.
#[expect(clippy::too_many_arguments, reason = "mirrors tab_segment's flat call shape")]
pub(crate) fn icon_segment(
    id: &'static str,
    label: &'static str,
    icon: Icon,
    role: TabIcon,
    enabled: bool,
    selected: bool,
    first: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let hue = match role {
        TabIcon::Now => theme.primary,
        TabIcon::Changes => theme.colors.success,
        TabIcon::Context => theme.yellow,
        TabIcon::Machines => theme.cyan,
        TabIcon::Manage => theme.colors.warning,
    };
    let (glyph, text) = if enabled {
        (hue, theme.foreground)
    } else {
        (theme.muted_foreground, theme.muted_foreground)
    };
    let (border, fill, hover) = (theme.border, theme.secondary, theme.secondary.opacity(0.5));
    let _ = first;
    div()
        .id(id)
        .h_full()
        .flex_none()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .text_color(text)
        .border_r_1()
        .border_color(border)
        .child(icon.with_size(px(16.0)).text_color(glyph))
        .child(label)
        .when(selected, |segment| segment.bg(fill))
        .when(enabled && !selected, |segment| {
            segment.cursor_pointer().hover(move |style| style.bg(hover))
        })
}

/// Button icons take the button's own text colour.
pub(crate) fn play_icon() -> Icon {
    Icon::default().data(PLAY).with_size(px(16.0))
}

pub(crate) fn send_icon() -> Icon {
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
const STACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M230.91,172A8,8,0,0,1,228,182.91l-96,56a8,8,0,0,1-8.06,0l-96-56A8,8,0,0,1,36,169.09l92,53.65,92-53.65A8,8,0,0,1,230.91,172ZM220,121.09l-92,53.65L36,121.09A8,8,0,0,0,28,134.91l96,56a8,8,0,0,0,8.06,0l96-56A8,8,0,1,0,220,121.09ZM24,80a8,8,0,0,1,4-6.91l96-56a8,8,0,0,1,8.06,0l96,56a8,8,0,0,1,0,13.82l-96,56a8,8,0,0,1-8.06,0l-96-56A8,8,0,0,1,24,80Zm23.88,0L128,126.74,208.12,80,128,33.26Z"/></svg>"#;
const MOUNTAINS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M164,80a28,28,0,1,0-28-28A28,28,0,0,0,164,80Zm0-40a12,12,0,1,1-12,12A12,12,0,0,1,164,40Zm90.88,155.92-54.56-92.08A15.87,15.87,0,0,0,186.55,96h0a15.85,15.85,0,0,0-13.76,7.84L146.63,148l-44.84-76.1a16,16,0,0,0-27.58,0L1.11,195.94A8,8,0,0,0,8,208H248a8,8,0,0,0,6.88-12.08ZM88,80l23.57,40H64.43ZM22,192l33-56h66l18.74,31.8,0,0L154,192Zm150.57,0-16.66-28.28L186.55,112,234,192Z"/></svg>"#;
const SLIDERS_HORIZONTAL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M40,88H73a32,32,0,0,0,62,0h81a8,8,0,0,0,0-16H135a32,32,0,0,0-62,0H40a8,8,0,0,0,0,16Zm64-24A16,16,0,1,1,88,80,16,16,0,0,1,104,64ZM216,168H199a32,32,0,0,0-62,0H40a8,8,0,0,0,0,16h97a32,32,0,0,0,62,0h17a8,8,0,0,0,0-16Zm-48,24a16,16,0,1,1,16-16A16,16,0,0,1,168,192Z"/></svg>"#;
const PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M232.4,114.49,88.32,26.35a16,16,0,0,0-16.2-.3A15.86,15.86,0,0,0,64,39.87V216.13A15.94,15.94,0,0,0,80,232a16.07,16.07,0,0,0,8.36-2.35L232.4,141.51a15.81,15.81,0,0,0,0-27ZM80,215.94V40l143.83,88Z"/></svg>"#;
const PAPER_PLANE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M227.32,28.68a16,16,0,0,0-15.66-4.08l-.15,0L19.57,82.84a16,16,0,0,0-2.49,29.8L102,154l41.3,84.87A15.86,15.86,0,0,0,157.74,248q.69,0,1.38-.06a15.88,15.88,0,0,0,14-11.51l58.2-191.94c0-.05,0-.1,0-.15A16,16,0,0,0,227.32,28.68ZM157.83,231.85l-.05.14,0-.07-40.06-82.3,48-48a8,8,0,0,0-11.31-11.31l-48,48L24.08,98.25l-.07,0,.14,0L216,40Z"/></svg>"#;
