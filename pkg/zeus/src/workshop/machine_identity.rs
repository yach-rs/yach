mod personal_validators;

use aves::coordination::SignedBody;
use gpui::{Context, Render, Subscription, Task, Window};
use hades::coordination::MachineBound;
use hades::enclave::RootStatus;
use hermes::{GlobalUnit, UserUnit};

use crate::application::shell::services::DomainServices;
use crate::components::layout::settings_section;
use crate::components::machine_row::{stored_certified_machines, stored_machine_status, stored_root_state};
use crate::components::project_store::ProjectStore;
use crate::labels::profile::full_hex;
use crate::labels::profile::personal_validators as validator_labels;

use personal_validators::PersonalValidatorsState;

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

/// The personal chain's validator section of Workshop → Machines.
pub(super) struct MachineIdentity {
    domains: DomainServices,
    root: Load<RootSnapshot>,
    certified: Load<CertifiedSnapshot>,
    /// This machine's lowercase hex key and its name, when the machine status is known.
    local: Option<(String, String)>,
    personal_validators: PersonalValidatorsState,
    generation: u64,
    _watches: [Option<Subscription>; 4],
    _names_watch: Task<()>,
}

impl MachineIdentity {
    pub(super) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut names = domains.machine_names.clone();
        let names_watch = cx.spawn(async move |weak, cx| {
            while names.changed().await.is_ok() {
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let mut view = Self {
            _names_watch: names_watch,
            domains,
            root: Load::Loading,
            certified: Load::Loading,
            local: None,
            personal_validators: PersonalValidatorsState::new(),
            generation: 0,
            _watches: [
                ProjectStore::watch_global(GlobalUnit::Enclave, cx, |view: &mut Self, cx| {
                    view.refresh_identity(cx);
                    view.refresh_personal_validators(cx);
                }),
                ProjectStore::watch_global(GlobalUnit::PersonalChain, cx, Self::refresh_personal_validators),
                ProjectStore::watch_global(GlobalUnit::Machine, cx, Self::refresh_identity),
                ProjectStore::watch_user(UserUnit::State, cx, Self::refresh_identity),
            ],
        };
        view.refresh_identity(cx);
        view.refresh_personal_validators(cx);
        view
    }

    fn refresh_identity(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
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
            let local = stored_machine_status(&domains)
                .await
                .ok()
                .map(|status| (status.inventory.local.machine_key, status.inventory.local.name));
            (root, certified, local)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    let (root, certified, local) = result.unwrap_or((Err(()), Err(()), None));
                    view.root = root.map_or(Load::Failed, Load::Ready);
                    view.certified = certified.map_or(Load::Failed, Load::Ready);
                    view.local = local;
                    view.sync_validator_draft();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// This machine's name where the key is its own, otherwise the name the user gave it or its short key.
    fn machine_name(&self, key: &[u8; 32]) -> String {
        let hex = full_hex(key);
        match &self.local {
            Some((local, name)) if *local == hex => name.clone(),
            _ => self.domains.machine_name(&hex),
        }
    }
}

impl Render for MachineIdentity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let validators = self.render_personal_validators(cx);
        settings_section(validator_labels::TITLE, None, validators, cx)
    }
}
