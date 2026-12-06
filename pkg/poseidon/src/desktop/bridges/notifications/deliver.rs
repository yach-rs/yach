//! Shows one branded desktop notification and reports which of its buttons the user pressed.

#[cfg(not(target_os = "macos"))]
use std::sync::OnceLock;
#[cfg(not(target_os = "macos"))]
use std::time::Duration;

#[cfg(not(target_os = "macos"))]
use notify_rust::{Hint, NotificationResponse};
use notify_rust::{Notification, Urgency};
#[cfg(not(target_os = "macos"))]
use tokio::time::timeout;

use zeus::labels::notifications as labels;

/// Freedesktop name Yach's launcher entry and windows share; development builds get their own.
#[cfg(not(target_os = "macos"))]
const DESKTOP_ENTRY: &str = if cfg!(debug_assertions) {
    "me.yach.dev"
} else {
    "me.yach"
};

/// The key a button reports back.
pub(super) const OPEN: &str = "open";

/// One notification, already worded.
pub(super) struct Shown {
    pub(super) title: &'static str,
    pub(super) body: String,
    pub(super) urgent: bool,
    /// Buttons beyond Open, as (key, label).
    pub(super) actions: Vec<(&'static str, &'static str)>,
    /// Whether Open (and clicking the body) leads anywhere.
    pub(super) openable: bool,
}

/// Shows `shown` and waits for the button the user pressed, if any. Buttons only exist on Linux.
pub(super) async fn show(shown: Shown) -> Option<String> {
    let mut notification = Notification::new();
    notification
        .appname(labels::APP_NAME)
        .summary(shown.title)
        .body(&shown.body);
    #[cfg(not(target_os = "macos"))]
    notification.hint(Hint::DesktopEntry(DESKTOP_ENTRY.to_owned()));
    #[cfg(target_os = "linux")]
    {
        if let Some(image) = brand_image() {
            notification.image_data(image.clone());
        }
        notification.urgency(if shown.urgent {
            Urgency::Critical
        } else {
            Urgency::Normal
        });
        if shown.openable {
            notification.action("default", labels::ACTION_OPEN);
            notification.action(OPEN, labels::ACTION_OPEN);
        }
        for (key, label) in &shown.actions {
            notification.action(key, label);
        }
        let handle = match timeout(Duration::from_secs(5), notification.show_async()).await {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => {
                tracing::error!(%error, "Desktop notification delivery failed");
                return None;
            }
            Err(error) => {
                tracing::error!(%error, "Desktop notification delivery timed out");
                return None;
            }
        };
        if !shown.openable && shown.actions.is_empty() {
            return None;
        }
        let mut chosen = None;
        handle
            .wait_for_action_async(|response| {
                chosen = match response {
                    NotificationResponse::Default => Some(OPEN.to_owned()),
                    NotificationResponse::Action(key) if key == "default" => Some(OPEN.to_owned()),
                    NotificationResponse::Action(key) => Some(key.clone()),
                    NotificationResponse::Reply(_) | NotificationResponse::Closed(_) => None,
                };
            })
            .await;
        chosen
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (Urgency::Normal, &shown.actions, shown.urgent, shown.openable);
        match tokio::task::spawn_blocking(move || notification.show().map(|_| ())).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "Desktop notification delivery failed"),
            Err(error) => tracing::error!(%error, "Desktop notification task failed"),
        }
        None
    }
}

/// The yak mark, decoded once and scaled to a notification-sized image.
#[cfg(target_os = "linux")]
fn brand_image() -> Option<&'static notify_rust::Image> {
    static IMAGE: OnceLock<Option<notify_rust::Image>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let decoded = image::load_from_memory_with_format(
                include_bytes!("../../../../../content/logos/yach_dark_tile.png"),
                image::ImageFormat::Png,
            )
            .map_err(|error| tracing::error!(%error, "Notification image could not be decoded"))
            .ok()?;
            let rgba = decoded
                .resize(128, 128, image::imageops::FilterType::Triangle)
                .into_rgba8();
            let (width, height) = rgba.dimensions();
            notify_rust::Image::from_rgba(i32::try_from(width).ok()?, i32::try_from(height).ok()?, rgba.into_raw())
                .map_err(|error| tracing::error!(%error, "Notification image is invalid"))
                .ok()
        })
        .as_ref()
}
