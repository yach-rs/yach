mod personal_validators;
mod sharing_notices;

use aves::coordination::{MachineBound, SignedBody};
use gpui::{Context, EventEmitter, ParentElement as _, Render, Styled as _, Subscription, Window, div};
use gpui_kit::component::ActiveTheme as _;
use hades::enclave::RootStatus;
use hades::ticket::ProjectId;
use hermes::{GlobalUnit, UserUnit};

use crate::application::shell::services::DomainServices;
use crate::components::layout::settings_section;
use crate::components::machine_row::{stored_certified_machines, stored_root_state};
use crate::components::project_store::ProjectStore;
use crate::labels::profile::full_hex;
use crate::labels::profile::{personal_validators as validator_labels, sharing_notices as notice_labels};

use personal_validators::PersonalValidatorsState;
use sharing_notices::SharingNoticesState;

#[derive(Clone)]
enum Load<T> {
    Loading,
    Ready(T),
    Failed,
}

struct RootSnapshot {
    status: RootStatus,
}

struct CertifiedSnapshot {
    bindings: Vec<SignedBody<MachineBound>>,
}

pub(super) struct OpenReceivedStories(pub(super) ProjectId);

/// The machine-wide validator and sharing sections of Workshop → Machines.
pub(super) struct MachineIdentity {
    domains: DomainServices,
    root: Load<RootSnapshot>,
    certified: Load<CertifiedSnapshot>,
    personal_validators: PersonalValidatorsState,
    sharing_notices: SharingNoticesState,
    generation: u64,
    _watches: [Option<Subscription>; 4],
}

impl EventEmitter<OpenReceivedStories> for MachineIdentity {}

impl MachineIdentity {
    pub(super) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            domains,
            root: Load::Loading,
            certified: Load::Loading,
            personal_validators: PersonalValidatorsState::new(),
            sharing_notices: SharingNoticesState::new(),
            generation: 0,
            _watches: [
                ProjectStore::watch_global(GlobalUnit::Enclave, cx, |view: &mut Self, cx| {
                    view.refresh_identity(cx);
                    view.refresh_personal_validators(cx);
                    view.refresh_sharing_notices(cx);
                }),
                ProjectStore::watch_global(GlobalUnit::PersonalChain, cx, |view: &mut Self, cx| {
                    view.refresh_personal_validators(cx);
                    view.refresh_sharing_notices(cx);
                }),
                ProjectStore::watch_global(GlobalUnit::Sharing, cx, |view: &mut Self, cx| {
                    view.refresh_sharing_notices(cx);
                }),
                ProjectStore::watch_user(UserUnit::State, cx, |view: &mut Self, cx| view.refresh_identity(cx)),
            ],
        };
        view.refresh_identity(cx);
        view.refresh_personal_validators(cx);
        view.refresh_sharing_notices(cx);
        view
    }

    fn refresh_identity(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.root = Load::Loading;
        self.certified = Load::Loading;
        let domains = self.domains.clone();
        let task = domains.runtime.clone().spawn(async move {
            let root = stored_root_state(&domains)
                .await
                .map(|(status, _)| RootSnapshot { status });
            let user = domains
                .store
                .user_state()
                .and_then(Result::ok)
                .and_then(|state| state.public_id);
            let certified = match user {
                Some(user) => stored_certified_machines(&domains, user)
                    .await
                    .map(|bindings| CertifiedSnapshot { bindings }),
                None => Err(()),
            };
            (root, certified)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    let (root, certified) = result.unwrap_or((Err(()), Err(())));
                    view.root = root.map_or(Load::Failed, Load::Ready);
                    view.certified = certified.map_or(Load::Failed, Load::Ready);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for MachineIdentity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let validators = self.render_personal_validators(cx);
        let notices = self.render_sharing_notices(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(settings_section(
                validator_labels::TITLE,
                Some(validator_labels::PURPOSE.into()),
                validators,
                cx,
            ))
            .child(
                div()
                    .w_full()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(settings_section(
                        notice_labels::TITLE,
                        Some(notice_labels::PURPOSE.into()),
                        notices,
                        cx,
                    )),
            )
    }
}
