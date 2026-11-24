//! Requests that reach the desktop window loop from outside a view: the tray, other launches, notifications.

use corv::DiscussSessionId;
use tokio::sync::mpsc;

use hades::ticket::TicketId;
use hades::utils::error::YachError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DesktopAction {
    Open,
    /// Bring up a window on one ticket or chat, as a notification's Open does.
    OpenTarget(OpenTarget),
    NewWindow,
    ToggleNotifications,
    ToggleDiscussServer,
    TogglePeerConnectivity,
    Restart,
    Quit,
}

/// Where an outside request (a notification) wants the window to show.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenTarget {
    Ticket(TicketId),
    Session(DiscussSessionId),
}

/// The desktop tray's checkboxes, which the window loop keeps in step with saved settings.
pub trait TrayControls {
    fn set_notifications(&self, enabled: bool);
    fn set_agents(&self, enabled: bool);
    fn set_agents_available(&self, available: bool);
    fn set_peer_connectivity(&self, enabled: bool);
    fn set_peer_connectivity_available(&self, available: bool);
}

/// Creates the tray once the backend is ready: the action queue, then notifications and peer connectivity.
pub type MakeTray =
    Box<dyn FnOnce(mpsc::Sender<DesktopAction>, bool, bool) -> Result<Box<dyn TrayControls>, YachError>>;
