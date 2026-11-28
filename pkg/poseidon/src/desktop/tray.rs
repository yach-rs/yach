use std::sync::Arc;

use image::imageops::FilterType;
use image::{ImageFormat, load_from_memory_with_format};
use tokio::sync::mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use zeus::labels::tray as labels;
use zeus::utils::desktop_action::{DesktopAction, TrayControls};

use hades::utils::error::YachError;

pub(crate) struct Tray {
    _icon: TrayIcon,
    notifications: CheckMenuItem,
    agents: CheckMenuItem,
    peer_connectivity: CheckMenuItem,
}

impl Tray {
    pub(crate) fn new(
        actions: mpsc::Sender<DesktopAction>,
        notifications_enabled: bool,
        peer_connectivity_enabled: bool,
    ) -> Result<Self, YachError> {
        let menu = Menu::new();
        let open = MenuItem::with_id(labels::TRAY_MENU_OPEN_ID, labels::TRAY_MENU_OPEN_LABEL, true, None);
        let new_window = MenuItem::with_id(labels::NEW_WINDOW_ID, labels::NEW_WINDOW_LABEL, true, None);

        let first_separator = PredefinedMenuItem::separator();
        let agents = CheckMenuItem::with_id(
            labels::TRAY_MENU_AGENTS_ID,
            labels::TRAY_MENU_AGENTS_LABEL,
            false,
            false,
            None,
        );
        let peer_connectivity = CheckMenuItem::with_id(
            labels::TRAY_MENU_PEER_ID,
            labels::TRAY_MENU_PEER_LABEL,
            true,
            peer_connectivity_enabled,
            None,
        );
        let notifications = CheckMenuItem::with_id(
            labels::TRAY_MENU_NOTIFICATIONS_ID,
            labels::TRAY_MENU_NOTIFICATIONS_LABEL,
            true,
            notifications_enabled,
            None,
        );
        let second_separator = PredefinedMenuItem::separator();
        let restart = MenuItem::with_id(
            labels::TRAY_MENU_RESTART_ID,
            labels::TRAY_MENU_RESTART_LABEL,
            true,
            None,
        );
        let quit = MenuItem::with_id(labels::TRAY_MENU_QUIT_ID, labels::TRAY_MENU_QUIT_LABEL, true, None);

        menu.append_items(&[
            &open,
            &new_window,
            &first_separator,
            &agents,
            &peer_connectivity,
            &notifications,
            &second_separator,
            &restart,
            &quit,
        ])?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(labels::APPLICATION_NAME)
            .with_icon(tray_icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        let menu_actions = actions.clone();

        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(action) = menu_action(event.id.as_ref()) {
                send_action(&menu_actions, action);
            }
        })));

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                send_action(&actions, DesktopAction::Open);
            }
        }));

        Ok(Self {
            _icon: icon,
            notifications,
            agents,
            peer_connectivity,
        })
    }
}

impl TrayControls for Tray {
    fn set_notifications(&self, enabled: bool) {
        self.notifications.set_checked(enabled);
    }

    fn set_agents(&self, enabled: bool) {
        self.agents.set_checked(enabled);
    }

    fn set_agents_available(&self, available: bool) {
        self.agents.set_enabled(available);
    }

    fn set_peer_connectivity(&self, enabled: bool) {
        self.peer_connectivity.set_checked(enabled);
    }

    fn set_peer_connectivity_available(&self, available: bool) {
        self.peer_connectivity.set_enabled(available);
    }
}

fn menu_action(id: &str) -> Option<DesktopAction> {
    match id {
        labels::TRAY_MENU_OPEN_ID => Some(DesktopAction::Open),
        labels::NEW_WINDOW_ID => Some(DesktopAction::NewWindow),
        labels::TRAY_MENU_NOTIFICATIONS_ID => Some(DesktopAction::ToggleNotifications),
        labels::TRAY_MENU_AGENTS_ID => Some(DesktopAction::ToggleDiscussServer),
        labels::TRAY_MENU_PEER_ID => Some(DesktopAction::TogglePeerConnectivity),
        labels::TRAY_MENU_RESTART_ID => Some(DesktopAction::Restart),
        labels::TRAY_MENU_QUIT_ID => Some(DesktopAction::Quit),
        _ => None,
    }
}

fn send_action(sender: &mpsc::Sender<DesktopAction>, action: DesktopAction) {
    if let Err(error) = sender.try_send(action) {
        tracing::error!(%error, "Desktop action could not be queued");
    }
}

fn tray_icon() -> Result<Icon, YachError> {
    let rgba = load_from_memory_with_format(include_bytes!("../../../content/logos/yach_tray.png"), ImageFormat::Png)?
        .resize(32, 32, FilterType::Lanczos3)
        .into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(Icon::from_rgba(rgba.into_raw(), width, height)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_actions_map_to_explicit_desktop_commands() {
        assert_eq!(menu_action(labels::TRAY_MENU_OPEN_ID), Some(DesktopAction::Open));
        assert_eq!(
            menu_action(labels::TRAY_MENU_NOTIFICATIONS_ID),
            Some(DesktopAction::ToggleNotifications)
        );
        assert_eq!(
            menu_action(labels::TRAY_MENU_AGENTS_ID),
            Some(DesktopAction::ToggleDiscussServer)
        );
        assert_eq!(
            menu_action(labels::TRAY_MENU_PEER_ID),
            Some(DesktopAction::TogglePeerConnectivity)
        );
        assert_eq!(menu_action(labels::TRAY_MENU_QUIT_ID), Some(DesktopAction::Quit));
        assert_eq!(menu_action("unrecognized"), None);
    }

    #[test]
    fn bundled_yach_icon_has_valid_rgba_dimensions() {
        assert!(tray_icon().is_ok());
    }
}
