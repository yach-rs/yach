//! The Me screen: the host's user and Bills, the hosts this phone may select, and the
//! phone's own display, reading and notification preferences.

use std::rc::Rc;

use hermes::{Snapshot, Store, UserUnit};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::common::{HostReason, HostStatus, avatar_image, status_reason};
use crate::shell::{Interaction, NotificationControls, SCREENS, host_store, reshow};
use crate::{MeDisplayChoice, MeDisplayField, MeTypography, MobileApp};

/// The phone's saved Chat visibility choices.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ChatViewingPreferences {
    tool_calls: Visibility,
    subagents: Visibility,
    thinking: Visibility,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Visibility {
    #[default]
    Default,
    AlwaysShow,
    AlwaysHide,
}

impl From<MeDisplayChoice> for Visibility {
    fn from(choice: MeDisplayChoice) -> Self {
        match choice {
            MeDisplayChoice::Default => Self::Default,
            MeDisplayChoice::AlwaysShow => Self::AlwaysShow,
            MeDisplayChoice::AlwaysHide => Self::AlwaysHide,
        }
    }
}

impl From<Visibility> for MeDisplayChoice {
    fn from(visibility: Visibility) -> Self {
        match visibility {
            Visibility::Default => Self::Default,
            Visibility::AlwaysShow => Self::AlwaysShow,
            Visibility::AlwaysHide => Self::AlwaysHide,
        }
    }
}

/// Restores phone-local viewing choices without consulting the paired host.
pub fn restore_chat_viewing(app: &MobileApp, saved: ChatViewingPreferences) {
    SCREENS.with(|screens| {
        let mut screens = screens.borrow_mut();
        let preferences = &mut screens.me.preferences;
        preferences.tool_calls = saved.tool_calls.into();
        preferences.subagents = saved.subagents.into();
        preferences.thinking = saved.thinking.into();
    });
    reshow(app);
}

/// How documents are set for reading.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingOptions {
    pub(crate) typography: MeTypography,
    pub(crate) text_scale: f32,
    pub(crate) line_height: f32,
}

impl Default for ReadingOptions {
    fn default() -> Self {
        Self {
            typography: MeTypography::default(),
            text_scale: 1.0,
            line_height: 1.65,
        }
    }
}

/// The phone's display preferences and its projection of device notification settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    pub(crate) tool_calls: MeDisplayChoice,
    pub(crate) subagents: MeDisplayChoice,
    pub(crate) thinking: MeDisplayChoice,
    pub(crate) reading: ReadingOptions,
    pub(crate) notifications: bool,
    events: Vec<NotificationEvent>,
}

/// One notification the user can switch on or off.
#[derive(Clone, Debug, PartialEq)]
struct NotificationEvent {
    id: &'static str,
    group: MeNotificationGroup,
    enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MeNotificationGroup {
    NeedsYou,
    Tickets,
    Problems,
}

impl Default for Preferences {
    /// Every notification the phone lists, switched as desktop switches it by default.
    fn default() -> Self {
        use MeNotificationGroup::{NeedsYou, Problems, Tickets};
        let events = [
            ("discuss-permission-requested", NeedsYou, true),
            ("discuss-question-asked", NeedsYou, true),
            ("gate-approval-due", NeedsYou, true),
            ("ticket-setup-approval-due", NeedsYou, true),
            ("gate-review-blocked", NeedsYou, true),
            ("ticket-phase-started", Tickets, false),
            ("ticket-phase-finished", Tickets, false),
            ("ticket-closed", Tickets, false),
            ("ticket-phase-failed", Problems, true),
            ("discuss-session-failed", Problems, true),
        ];
        Self {
            tool_calls: MeDisplayChoice::default(),
            subagents: MeDisplayChoice::default(),
            thinking: MeDisplayChoice::default(),
            reading: ReadingOptions::default(),
            notifications: false,
            events: events
                .into_iter()
                .map(|(id, group, enabled)| NotificationEvent { id, group, enabled })
                .collect(),
        }
    }
}

fn notification_label(app: &MobileApp, id: &str) -> slint::SharedString {
    let labels = app.global::<crate::MobileLabels>();
    match id {
        "discuss-permission-requested" => labels.get_notification_discuss_permission_requested(),
        "discuss-question-asked" => labels.get_notification_discuss_question_asked(),
        "gate-approval-due" => labels.get_notification_gate_approval_due(),
        "ticket-setup-approval-due" => labels.get_notification_ticket_setup_approval_due(),
        "gate-review-blocked" => labels.get_notification_gate_review_blocked(),
        "ticket-phase-started" => labels.get_notification_ticket_phase_started(),
        "ticket-phase-finished" => labels.get_notification_ticket_phase_finished(),
        "ticket-closed" => labels.get_notification_ticket_closed(),
        "ticket-phase-failed" => labels.get_notification_ticket_phase_failed(),
        "discuss-session-failed" => labels.get_notification_discuss_session_failed(),
        _ => Default::default(),
    }
}

/// The Me screen's preferences, known hosts and retained row models.
#[derive(Default)]
pub(crate) struct Me {
    pub(crate) preferences: Preferences,
    notifications_available: bool,
    hosts: Rc<VecModel<crate::UOptionData>>,
    notification_sections: Rc<VecModel<crate::MeNotificationSection>>,
    notification_rows: [Rc<VecModel<crate::MeNotification>>; 3],
}

impl Me {
    fn host_label(id: &str) -> &str {
        id.get(..12).unwrap_or(id)
    }

    /// `hosts` are the machines this phone may select; the user shown is the selected host's.
    pub(crate) fn model(
        &self,
        app: &MobileApp,
        snapshot: &Snapshot,
        store: Option<&Store>,
        hosts: &[String],
    ) -> crate::MeModel {
        let mut view = crate::MeModel::default();
        let user = store.and_then(Store::user_state);
        let (status, _) = status_reason(&match &user {
            None => HostStatus::Loading,
            Some(Ok(_)) => HostStatus::Populated,
            Some(Err(())) => HostStatus::ErrorWithRetry(HostReason::HostError),
        });
        view.status = status;
        let user = user.and_then(Result::ok);
        if let Some(user) = &user {
            view.name = user.display_name.clone().unwrap_or_default().into();
            view.avatar_letter = user.avatar_letter.clone().unwrap_or_default().into();
            view.bill_count = user.bills.len().to_string().into();
        }
        let avatar = store.and_then(Store::avatar).and_then(Result::ok);
        view.avatar = avatar
            .and_then(|avatar| avatar_image(&avatar))
            .unwrap_or_default();
        view.selected_host = snapshot
            .selected_host
            .as_ref()
            .map(|host| {
                if host.display_name == host.id.to_string() {
                    Self::host_label(&host.display_name).to_owned()
                } else {
                    host.display_name.clone()
                }
            })
            .unwrap_or_default()
            .into();
        view.host_state = match snapshot.connection {
            hermes::ConnectionPhase::ConnectedProof => crate::MeHostState::Connected,
            hermes::ConnectionPhase::Failed | hermes::ConnectionPhase::TransportUnavailable => {
                crate::MeHostState::Unreachable
            }
            hermes::ConnectionPhase::WaitingForHost => crate::MeHostState::Disconnected,
            _ => crate::MeHostState::Checking,
        };
        let selected_host = snapshot
            .selected_host
            .as_ref()
            .map(|host| host.id.to_string());
        view.selected_host_index = selected_host
            .and_then(|selected| hosts.iter().position(|host| host == &selected))
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1);
        self.hosts.set_vec(
            hosts
                .iter()
                .map(|host| crate::UOptionData {
                    value: host.into(),
                    text: Self::host_label(host).into(),
                    enabled: true,
                })
                .collect::<Vec<_>>(),
        );
        view.hosts = ModelRc::from(self.hosts.clone());
        let preferences = &self.preferences;
        view.tool_calls = preferences.tool_calls;
        view.subagents = preferences.subagents;
        view.thinking = preferences.thinking;
        view.typography = preferences.reading.typography;
        view.text_size = preferences.reading.text_scale;
        view.line_height = preferences.reading.line_height;
        view.notifications = preferences.notifications;
        view.notifications_available = self.notifications_available;
        let labels = app.global::<crate::MobileLabels>();
        let sections = [
            (MeNotificationGroup::NeedsYou, labels.get_me_needs_you()),
            (MeNotificationGroup::Tickets, labels.get_me_tickets()),
            (MeNotificationGroup::Problems, labels.get_me_problems()),
        ];
        self.notification_sections.set_vec(
            sections
                .into_iter()
                .zip(&self.notification_rows)
                .map(|((group, title), rows)| {
                    rows.set_vec(
                        preferences
                            .events
                            .iter()
                            .filter(|event| event.group == group)
                            .map(|event| crate::MeNotification {
                                id: event.id.into(),
                                label: notification_label(app, event.id),
                                enabled: event.enabled,
                            })
                            .collect::<Vec<_>>(),
                    );
                    crate::MeNotificationSection {
                        title,
                        events: ModelRc::from(rows.clone()),
                    }
                })
                .collect::<Vec<_>>(),
        );
        view.notification_sections = ModelRc::from(self.notification_sections.clone());
        view
    }
}

impl Interaction {
    pub(crate) fn bind_me(
        &self,
        app: &MobileApp,
        refresh_facts: Rc<dyn Fn()>,
        notifications: Option<NotificationControls>,
        save_chat_viewing: Rc<dyn Fn(ChatViewingPreferences)>,
    ) {
        /// Changes the phone's preferences and redraws.
        fn prefer(app: &Weak<MobileApp>, change: impl FnOnce(&mut Preferences)) {
            if let Some(app) = app.upgrade() {
                SCREENS.with(|screens| change(&mut screens.borrow_mut().me.preferences));
                reshow(&app);
            }
        }
        let weak = app.as_weak();
        app.on_me_display_changed(move |field, value| {
            prefer(&weak, |preferences| {
                match field {
                    MeDisplayField::ToolCalls => preferences.tool_calls = value,
                    MeDisplayField::Subagents => preferences.subagents = value,
                    MeDisplayField::Thinking => preferences.thinking = value,
                }
                save_chat_viewing(ChatViewingPreferences {
                    tool_calls: preferences.tool_calls.into(),
                    subagents: preferences.subagents.into(),
                    thinking: preferences.thinking.into(),
                });
            });
        });
        let weak = app.as_weak();
        app.on_me_typography_changed(move |value| prefer(&weak, |preferences| preferences.reading.typography = value));
        let weak = app.as_weak();
        app.on_me_text_size_changed(move |value| prefer(&weak, |preferences| preferences.reading.text_scale = value));
        let weak = app.as_weak();
        app.on_me_line_height_changed(move |value| {
            prefer(&weak, |preferences| preferences.reading.line_height = value)
        });
        if let Some(notifications) = notifications {
            SCREENS.with(|screens| {
                let mut screens = screens.borrow_mut();
                screens.me.notifications_available = true;
                let preferences = &mut screens.me.preferences;
                preferences.notifications = (notifications.read)("enabled", false);
                for event in &mut preferences.events {
                    event.enabled = (notifications.read)(event.id, event.enabled);
                }
            });
            let weak = app.as_weak();
            let write = Rc::clone(&notifications.write);
            app.on_me_notifications_changed(move |value| {
                prefer(&weak, |preferences| {
                    if write("enabled", value) {
                        preferences.notifications = value;
                    }
                });
            });
            let weak = app.as_weak();
            app.on_me_notification_changed(move |id, value| {
                prefer(&weak, |preferences| {
                    if let Some(event) = preferences
                        .events
                        .iter_mut()
                        .find(|event| event.id == id.as_str())
                        && (notifications.write)(event.id, value)
                    {
                        event.enabled = value;
                    }
                });
            });
        }
        let refresh = Rc::clone(&refresh_facts);
        app.on_open_me(move || refresh());
        app.on_me_retry_profile(move || {
            if let Some(store) = host_store() {
                store.refresh_user(UserUnit::State);
                store.refresh_user(UserUnit::Avatar);
            }
            refresh_facts();
        });
    }
}
