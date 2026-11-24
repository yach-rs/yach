//! The slim app row: application menu, workspace switcher, command palette and the user's avatar.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window, div, img, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Selectable as _, button::ButtonVariants as _};

use super::view::YachUserInterface;
use crate::application::overlays::coordinator::Overlay;
use crate::components::Button;
use crate::components::layout::PAGE_PADDING;
use crate::dashboard::DashboardEvent;
use crate::labels::{profile as profile_labels, switcher as labels};

/// Height of the app row, rule included.
pub(crate) const APP_ROW_HEIGHT: f32 = 35.0;

const MONITOR_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/></svg>"#;
// Lucide message-circle, supplied by gpui-kit-assets but not in its default icon set.
const CHAT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.992 16.342a2 2 0 0 1 .094 1.167l-1.065 3.29a1 1 0 0 0 1.236 1.168l3.413-.998a2 2 0 0 1 1.099.092 10 10 0 1 0-4.777-4.719"/></svg>"#;
const BOT_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/></svg>"#;
const TERMINAL_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/></svg>"#;
const WRENCH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/></svg>"#;
const REPORTS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 3v17h17"/><path d="M8 16v-4M12 16V7M16 16v-6M20 16V5"/></svg>"#;
// Lucide search: the command palette.
const COMMAND_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/></svg>"#;
// Lucide keyboard.
const SHORTCUTS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/></svg>"#;
// Lucide settings.
const SETTINGS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/></svg>"#;

/// The workspaces a user can switch between; Myself is a sheet opened from the avatar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceChoice {
    Machine,
    Chat,
    Agents,
    Terminal,
    Workshop,
    Reports,
}

impl WorkspaceChoice {
    /// The switcher's buttons, in order.
    const SWITCHER: [Self; 6] = [
        Self::Machine,
        Self::Chat,
        Self::Terminal,
        Self::Workshop,
        Self::Agents,
        Self::Reports,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Machine => "workspace-machine",
            Self::Chat => "workspace-chat",
            Self::Agents => "workspace-agents",
            Self::Terminal => "workspace-terminal",
            Self::Workshop => "workspace-workshop",
            Self::Reports => "workspace-reports",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Machine => labels::MACHINE,
            Self::Chat => labels::CHAT,
            Self::Agents => labels::AGENTS,
            Self::Terminal => labels::TERMINAL,
            Self::Workshop => labels::WORKSHOP,
            Self::Reports => labels::REPORTS,
        }
    }

    fn accessibility_label(self) -> &'static str {
        match self {
            Self::Machine => labels::SELECT_MACHINE,
            Self::Chat => labels::SELECT_CHAT,
            Self::Agents => labels::SELECT_AGENTS,
            Self::Terminal => labels::SELECT_TERMINAL,
            Self::Workshop => labels::SELECT_WORKSHOP,
            Self::Reports => labels::SELECT_REPORTS,
        }
    }

    fn icon(self) -> Icon {
        let data = match self {
            Self::Machine => MONITOR_ICON,
            Self::Chat => CHAT_ICON,
            Self::Agents => BOT_ICON,
            Self::Terminal => TERMINAL_ICON,
            Self::Workshop => WRENCH_ICON,
            Self::Reports => REPORTS_ICON,
        };
        Icon::default().data(data)
    }

    fn available(self, workshop_visible: bool) -> bool {
        !matches!(self, Self::Workshop) || workshop_visible
    }
}

impl YachUserInterface {
    /// Switches to a workspace from the app row.
    pub(crate) fn select_workspace_choice(&mut self, choice: WorkspaceChoice, cx: &mut Context<Self>) {
        match choice {
            WorkspaceChoice::Machine | WorkspaceChoice::Agents => self.select_project_collection(choice, cx),
            WorkspaceChoice::Chat => self.select_chat(cx),
            WorkspaceChoice::Terminal => self.select_terminal(cx),
            WorkspaceChoice::Reports => self.select_reports(cx),
            WorkspaceChoice::Workshop => self.select_workshop(cx),
        }
        cx.notify();
    }

    /// Hamburger (or the open menubar) and switcher on the left; ⌘ and the avatar on the right.
    pub(crate) fn app_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let menu = self.overlays.update(cx, |host, cx| host.menu(window, cx));
        let (selected, workshop_visible, myself_open) = {
            let host = self.overlays.read(cx);
            (
                host.selector_choice(),
                host.workshop_visible(),
                host.current() == Some(Overlay::Myself),
            )
        };
        let letter = self
            .user_state
            .as_ref()
            .and_then(|state| state.avatar_letter.clone())
            .unwrap_or_else(|| profile_labels::AVATAR_UNAVAILABLE.to_owned())
            .to_uppercase();
        let theme = cx.theme();
        let (inset, border, accent, foreground, current) = (
            theme.sidebar,
            theme.border,
            theme.primary,
            theme.primary_foreground,
            theme.primary.opacity(0.26),
        );
        let switcher = WorkspaceChoice::SWITCHER.into_iter().map(|choice| {
            let button = Button::new(choice.id())
                .ghost()
                .accessibility_label(choice.accessibility_label())
                .tooltip(choice.name())
                .disabled(!choice.available(workshop_visible))
                .w(px(28.0))
                .h(px(24.0))
                .rounded(px(2.0))
                .on_click(cx.listener(move |shell, _, _, cx| shell.select_workspace_choice(choice, cx)));
            let button = button.icon(choice.icon());
            div()
                .rounded(px(2.0))
                .when(selected == choice, |cell| cell.bg(current))
                .child(button)
        });
        let commands = Button::new("app-row-commands")
            .debug_selector(|| "app-row-commands".to_owned())
            .ghost()
            .icon(Icon::default().data(COMMAND_ICON))
            .accessibility_label(labels::COMMANDS)
            .tooltip(labels::COMMANDS)
            .w(px(28.0))
            .h(px(24.0))
            .rounded(px(2.0))
            .on_click(cx.listener(|shell, _, _, cx| {
                shell
                    .pending_dashboard_events
                    .push(DashboardEvent::OpenCommandPalette);
                cx.notify();
            }));
        let overlay_button = |id: &'static str, icon: &'static [u8], label: &'static str, overlay: Overlay| {
            Button::new(id)
                .ghost()
                .icon(Icon::default().data(icon))
                .accessibility_label(label)
                .tooltip(label)
                .w(px(28.0))
                .h(px(24.0))
                .rounded(px(2.0))
                .on_click(cx.listener(move |shell, _, window, cx| shell.toggle_overlay(overlay, window, cx)))
        };
        let shortcuts = overlay_button(
            "app-row-shortcuts",
            SHORTCUTS_ICON,
            labels::SHORTCUTS,
            Overlay::KeyboardShortcuts,
        );
        let settings = overlay_button(
            "app-row-settings",
            SETTINGS_ICON,
            labels::SETTINGS,
            Overlay::ApplicationSettings,
        );
        let avatar = Button::new("app-row-avatar")
            .text()
            .rounded_full()
            .accessibility_label(labels::SELECT_MYSELF)
            .tooltip(labels::MYSELF)
            .selected(myself_open)
            .on_click(cx.listener(|shell, _, window, cx| shell.select_myself(window, cx)))
            .child(
                div()
                    .size(px(20.0))
                    .rounded_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent)
                    .text_color(foreground)
                    .text_size(px(12.0))
                    .child(match self.avatar.clone() {
                        Some(image) => img(image).size(px(20.0)).rounded_full().into_any_element(),
                        None => div().child(letter).into_any_element(),
                    }),
            );
        div()
            .w_full()
            .h(px(APP_ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.0))
            // The 32px icon buttons pad their glyphs by 8px, so 16px puts the first and last glyphs on the page gutter.
            .px(px(PAGE_PADDING - 8.0))
            .bg(inset)
            .border_b_1()
            .border_color(border)
            .child(menu)
            .child(div().w(px(1.0)).h(px(16.0)).mx(px(4.0)).bg(border))
            .children(switcher)
            .child(div().flex_1())
            .child(commands)
            .child(shortcuts)
            .child(settings)
            .child(avatar)
            .into_any_element()
    }
}
