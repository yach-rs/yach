use image::imageops::FilterType;
use image::{ImageFormat, load_from_memory_with_format};
use tokio::sync::mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::application_runtime::DesktopAction;
use crate::application_ui::labels::tray::{
    APPLICATION_NAME, TRAY_MENU_NOTIFICATIONS_ID, TRAY_MENU_NOTIFICATIONS_LABEL, TRAY_MENU_OPEN_ID,
    TRAY_MENU_OPEN_LABEL, TRAY_MENU_QUIT_ID, TRAY_MENU_QUIT_LABEL,
};
use crate::utils::error::YachError;

pub(crate) struct Tray {
    _icon: TrayIcon,
    notifications: CheckMenuItem,
}

impl Tray {
    pub(crate) fn new(actions: mpsc::Sender<DesktopAction>, enabled: bool) -> Result<Self, YachError> {
        let menu = Menu::new();
        let open = MenuItem::with_id(TRAY_MENU_OPEN_ID, TRAY_MENU_OPEN_LABEL, true, None);

        let notifications = CheckMenuItem::with_id(
            TRAY_MENU_NOTIFICATIONS_ID,
            TRAY_MENU_NOTIFICATIONS_LABEL,
            true,
            enabled,
            None,
        );
        let quit = MenuItem::with_id(TRAY_MENU_QUIT_ID, TRAY_MENU_QUIT_LABEL, true, None);

        menu.append_items(&[&open, &notifications, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(APPLICATION_NAME)
            .with_icon(tray_icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        let menu_actions = actions.clone();

        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some(action) = menu_action(event.id.as_ref()) {
                send_action(&menu_actions, action);
            }
        }));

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
        })
    }

    pub(crate) fn set_notifications(&self, enabled: bool) {
        self.notifications.set_checked(enabled);
    }
}

fn menu_action(id: &str) -> Option<DesktopAction> {
    match id {
        TRAY_MENU_OPEN_ID => Some(DesktopAction::Open),
        TRAY_MENU_NOTIFICATIONS_ID => Some(DesktopAction::ToggleNotifications),
        TRAY_MENU_QUIT_ID => Some(DesktopAction::Quit),
        _ => None,
    }
}

fn send_action(sender: &mpsc::Sender<DesktopAction>, action: DesktopAction) {
    if let Err(error) = sender.try_send(action) {
        tracing::error!(%error, "Desktop action could not be queued");
    }
}

fn tray_icon() -> Result<Icon, YachError> {
    let rgba = load_from_memory_with_format(include_bytes!("../../logos/yach_tray.png"), ImageFormat::Png)?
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
        assert_eq!(menu_action(TRAY_MENU_OPEN_ID), Some(DesktopAction::Open));
        assert_eq!(
            menu_action(TRAY_MENU_NOTIFICATIONS_ID),
            Some(DesktopAction::ToggleNotifications)
        );
        assert_eq!(menu_action(TRAY_MENU_QUIT_ID), Some(DesktopAction::Quit));
        assert_eq!(menu_action("unrecognized"), None);
    }

    #[test]
    fn bundled_yach_icon_has_valid_rgba_dimensions() {
        assert!(tray_icon().is_ok());
    }
}
