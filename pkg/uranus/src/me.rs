//! The Me screen: the host's user and Bills, the hosts this phone may select, and the
//! phone's own display, reading and notification preferences.

use std::collections::BTreeMap;
use std::rc::Rc;

use hermes::{Snapshot, Store, UserUnit};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};

use crate::common::{HostReason, HostStatus, avatar_image, status_reason};
use crate::shell::{Interaction, NotificationControls, SCREENS, host_store, reshow};
use crate::{MeDisplayChoice, MeDisplayField, MeTypography, MobileApp};

/// The phone's saved display and reading choices, independent of the paired host.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct MobilePreferences {
    tool_calls: Visibility,
    subagents: Visibility,
    thinking: Visibility,
    palette: String,
    #[serde(with = "Typography")]
    typography: MeTypography,
    text_scale: f32,
    line_height: f32,
    line_numbers: bool,
    show_blame: bool,
    content_width: f32,
    tasks_by_title: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "MeTypography", rename_all = "snake_case")]
enum Typography {
    Default,
    Literata,
    Geist,
    Warm,
    Technical,
}

impl Default for MobilePreferences {
    fn default() -> Self {
        let reading = ReadingOptions::default();
        Self {
            tool_calls: Visibility::default(),
            subagents: Visibility::default(),
            thinking: Visibility::default(),
            palette: String::new(),
            typography: reading.typography,
            text_scale: reading.text_scale,
            line_height: reading.line_height,
            line_numbers: true,
            show_blame: false,
            content_width: 100.0,
            tasks_by_title: false,
        }
    }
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
pub fn restore_mobile_preferences(app: &MobileApp, saved: MobilePreferences) {
    let theme = app.global::<crate::MobileTheme>();
    let palette = theme
        .get_palettes()
        .iter()
        .position(|palette| palette.name.as_str() == saved.palette.as_str());
    theme.set_palette_index(
        palette
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or_default(),
    );
    theme.set_typography(saved.typography);
    theme.invoke_apply();
    app.set_file_line_numbers(saved.line_numbers);
    app.set_file_show_blame(saved.show_blame);
    app.set_file_content_width(saved.content_width.clamp(5.0, 100.0));
    app.set_tasks_by_title(saved.tasks_by_title);
    SCREENS.with(|screens| {
        let mut screens = screens.borrow_mut();
        let preferences = &mut screens.me.preferences;
        preferences.tool_calls = saved.tool_calls.into();
        preferences.subagents = saved.subagents.into();
        preferences.thinking = saved.thinking.into();
        preferences.reading = ReadingOptions {
            typography: saved.typography,
            text_scale: saved.text_scale.clamp(0.5, 2.0),
            line_height: saved.line_height.clamp(1.0, 2.5),
        };
    });
    reshow(app);
}

fn viewing_preferences(app: &MobileApp, preferences: &Preferences) -> MobilePreferences {
    MobilePreferences {
        tool_calls: preferences.tool_calls.into(),
        subagents: preferences.subagents.into(),
        thinking: preferences.thinking.into(),
        palette: app
            .global::<crate::MobileTheme>()
            .get_palette_name()
            .to_string(),
        typography: preferences.reading.typography,
        text_scale: preferences.reading.text_scale,
        line_height: preferences.reading.line_height,
        line_numbers: app.get_file_line_numbers(),
        show_blame: app.get_file_show_blame(),
        content_width: app.get_file_content_width(),
        tasks_by_title: app.get_tasks_by_title(),
    }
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
    host_names: BTreeMap<String, String>,
    notification_sections: Rc<VecModel<crate::MeNotificationSection>>,
    notification_rows: [Rc<VecModel<crate::MeNotification>>; 3],
}

impl Me {
    fn host_label<'a>(&'a self, id: &'a str) -> &'a str {
        self.host_names
            .get(id)
            .map(String::as_str)
            .unwrap_or_else(|| id.get(..12).unwrap_or(id))
    }

    /// `hosts` are the machines this phone may select; the user shown is the selected host's.
    pub(crate) fn model(
        &mut self,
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
        let selected_host = snapshot
            .selected_host
            .as_ref()
            .map(|host| host.id.to_string());
        if let (Some(host), Some(id)) = (&snapshot.selected_host, &selected_host) {
            if snapshot.connection == hermes::ConnectionPhase::ConnectedProof
                && host.display_name != *id
                && self.host_names.get(id) != Some(&host.display_name)
            {
                self.host_names
                    .insert(id.clone(), host.display_name.clone());
            }
            view.selected_host = self.host_label(id).into();
        }
        view.host_state = match snapshot.connection {
            hermes::ConnectionPhase::ConnectedProof => crate::MeHostState::Connected,
            hermes::ConnectionPhase::Failed | hermes::ConnectionPhase::TransportUnavailable => {
                crate::MeHostState::Unreachable
            }
            hermes::ConnectionPhase::WaitingForHost => crate::MeHostState::Disconnected,
            _ => crate::MeHostState::Checking,
        };
        view.selected_host_index = selected_host
            .and_then(|selected| hosts.iter().position(|host| host == &selected))
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1);
        self.hosts.set_vec(
            hosts
                .iter()
                .map(|host| crate::UOptionData {
                    value: host.into(),
                    text: self.host_label(host).into(),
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
        save_mobile_preferences: Rc<dyn Fn(MobilePreferences)>,
    ) {
        /// Changes the phone's preferences and redraws.
        fn prefer(app: &Weak<MobileApp>, change: impl FnOnce(&mut Preferences)) {
            if let Some(app) = app.upgrade() {
                SCREENS.with(|screens| change(&mut screens.borrow_mut().me.preferences));
                reshow(&app);
            }
        }
        let weak = app.as_weak();
        app.on_save_viewing_preferences(move || {
            if let Some(app) = weak.upgrade() {
                let saved = SCREENS.with(|screens| viewing_preferences(&app, &screens.borrow().me.preferences));
                save_mobile_preferences(saved);
            }
        });
        fn prefer_viewing(app: &Weak<MobileApp>, change: impl FnOnce(&mut Preferences)) {
            prefer(app, change);
            if let Some(app) = app.upgrade() {
                app.invoke_save_viewing_preferences();
            }
        }
        let weak = app.as_weak();
        app.on_me_display_changed(move |field, value| {
            prefer_viewing(&weak, |preferences| match field {
                MeDisplayField::ToolCalls => preferences.tool_calls = value,
                MeDisplayField::Subagents => preferences.subagents = value,
                MeDisplayField::Thinking => preferences.thinking = value,
            });
        });
        let weak = app.as_weak();
        app.on_me_typography_changed(move |value| {
            prefer_viewing(&weak, |preferences| preferences.reading.typography = value);
        });
        let weak = app.as_weak();
        app.on_me_text_size_changed(move |value| {
            prefer_viewing(&weak, |preferences| preferences.reading.text_scale = value)
        });
        let weak = app.as_weak();
        app.on_me_line_height_changed(move |value| {
            prefer_viewing(&weak, |preferences| preferences.reading.line_height = value)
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

#[cfg(test)]
mod tests {
    use super::{Me, MobilePreferences, Visibility};
    use crate::MeTypography;

    #[test]
    fn selector_distinguishes_hosts_with_the_same_short_id() {
        let mut me = Me::default();
        me.host_names
            .insert("0123456789aba".into(), "Office desktop".into());
        me.host_names
            .insert("0123456789abb".into(), "Laptop".into());
        assert_eq!(me.host_label("0123456789aba"), "Office desktop");
        assert_eq!(me.host_label("0123456789abb"), "Laptop");
        assert_eq!(me.host_label("0123456789abc"), "0123456789ab");
    }

    #[test]
    fn legacy_chat_settings_keep_visibility_and_fill_reading_defaults() {
        let saved: MobilePreferences = serde_json::from_str(r#"{"thinking":"always_hide"}"#).unwrap();

        assert!(matches!(saved.thinking, Visibility::AlwaysHide));
        assert_eq!(saved.typography, MeTypography::Default);
        assert_eq!(saved.text_scale, 1.0);
        assert_eq!(saved.line_height, 1.65);
        assert!(saved.line_numbers);
        assert!(!saved.show_blame);
        assert_eq!(saved.content_width, 100.0);
        assert!(!saved.tasks_by_title);
    }

    #[test]
    fn non_default_viewing_preferences_round_trip() {
        let saved = serde_json::json!({
            "tool_calls": "always_show", "subagents": "always_hide", "thinking": "default",
            "palette": "Tokyo Night", "typography": "technical", "text_scale": 1.25,
            "line_height": 2.0, "line_numbers": false, "show_blame": true,
            "content_width": 80.0, "tasks_by_title": true,
        });
        let decoded: MobilePreferences = serde_json::from_value(saved.clone()).unwrap();

        assert_eq!(serde_json::to_value(decoded).unwrap(), saved);
    }
}
