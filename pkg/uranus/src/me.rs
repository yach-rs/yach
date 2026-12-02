//! The Me screen: the host's user and Bills, the hosts this phone may select, and the
//! phone's own display, reading and notification preferences.

use std::rc::Rc;

use hermes::{Snapshot, Store, UserUnit};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::common::{HostReason, HostStatus, image, status_reason};
use crate::shell::{Interaction, SCREENS, host_store, reshow};
use crate::{MeDisplayChoice, MeDisplayField, MeNotificationGroup, MeTypography, MobileApp};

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

/// The phone's preferences, held for this session only; they do not enable OS delivery.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    pub(crate) tool_calls: MeDisplayChoice,
    pub(crate) subagents: MeDisplayChoice,
    pub(crate) thinking: MeDisplayChoice,
    pub(crate) reading: ReadingOptions,
    pub(crate) notifications: bool,
    pub(crate) events: Vec<NotificationEvent>,
}

/// One notification the user can switch on or off.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NotificationEvent {
    pub(crate) id: &'static str,
    pub(crate) group: MeNotificationGroup,
    pub(crate) enabled: bool,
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
    hosts: Rc<VecModel<crate::MeHost>>,
    bills: Rc<VecModel<crate::MeBill>>,
    events: Rc<VecModel<crate::MeNotification>>,
}

impl Me {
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
        view.avatar = avatar.and_then(|avatar| image(&avatar)).unwrap_or_default();
        self.bills.set_vec(
            user.iter()
                .flat_map(|user| &user.bills)
                .map(|bill| crate::MeBill {
                    description: bill.reason.clone().into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        );
        view.bills = ModelRc::from(self.bills.clone());
        view.selected_host = snapshot
            .selected_host
            .as_ref()
            .map(|host| host.id.to_string())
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
        self.hosts.set_vec(
            hosts
                .iter()
                .map(|host| crate::MeHost {
                    id: host.into(),
                    name: host.into(),
                    ..Default::default()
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
        self.events.set_vec(
            preferences
                .events
                .iter()
                .map(|event| crate::MeNotification {
                    id: event.id.into(),
                    label: notification_label(app, event.id),
                    group: event.group,
                    enabled: event.enabled,
                })
                .collect::<Vec<_>>(),
        );
        view.events = ModelRc::from(self.events.clone());
        view
    }
}

impl Interaction {
    pub(crate) fn bind_me(&self, app: &MobileApp, refresh_facts: Rc<dyn Fn()>) {
        /// Changes the phone's preferences and redraws.
        fn prefer(app: &Weak<MobileApp>, change: impl FnOnce(&mut Preferences)) {
            if let Some(app) = app.upgrade() {
                SCREENS.with(|screens| change(&mut screens.borrow_mut().me.preferences));
                reshow(&app);
            }
        }
        let weak = app.as_weak();
        app.on_me_display_changed(move |field, value| {
            prefer(&weak, |preferences| match field {
                MeDisplayField::ToolCalls => preferences.tool_calls = value,
                MeDisplayField::Subagents => preferences.subagents = value,
                MeDisplayField::Thinking => preferences.thinking = value,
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
        let weak = app.as_weak();
        app.on_me_notifications_changed(move |value| prefer(&weak, |preferences| preferences.notifications = value));
        let weak = app.as_weak();
        app.on_me_notification_changed(move |id, value| {
            prefer(&weak, |preferences| {
                if let Some(event) = preferences
                    .events
                    .iter_mut()
                    .find(|event| event.id == id.as_str())
                {
                    event.enabled = value;
                }
            });
        });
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
