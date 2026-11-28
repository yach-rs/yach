use aves::coordination::{MachineId, PublicKey};
use gpui::prelude::*;
use gpui::{Context, Div, div, px};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Disableable as _, Sizable as _};

use crate::components::Button;
use crate::components::layout::section_header;
use crate::labels::profile as profile_labels;
use crate::labels::profile::personal_validators as labels;
use hades::enclave::certificates::CreatorDescriptorState;
use hades::enclave::{ReadCreatorDescriptorStateInput, RootStatus, SelectPersonalCreatorInput};
use hades::user::{
    PersonalChainPendingReason, PersonalChainState, PersonalValidatorRoster, PersonalValidatorSubmissionState,
    PersonalValidatorUpdate, ReadPersonalChainStateInput, ReadPersonalValidatorsInput, SetPersonalValidatorsInput,
    dispatch_read_personal_chain_state, dispatch_read_personal_validators, dispatch_set_personal_validators,
};

use hermes::GlobalUnit;

use super::{Load, MachineIdentity, RootSnapshot, full_hex};

#[derive(Clone)]
pub(super) struct PersonalValidatorsState {
    chain: Load<PersonalChainState>,
    roster: Load<PersonalValidatorRoster>,
    creator: Load<CreatorDescriptorState>,
    draft: Vec<(MachineId, u32)>,
    total: u64,
    update: Option<PersonalValidatorUpdate>,
    busy: bool,
    failed: bool,
    creator_busy: bool,
    creator_failed: bool,
    dirty: bool,
    generation: u64,
}

impl PersonalValidatorsState {
    pub(super) fn new() -> Self {
        Self {
            chain: Load::Loading,
            roster: Load::Loading,
            creator: Load::Loading,
            draft: Vec::new(),
            total: 0,
            update: None,
            busy: false,
            failed: false,
            creator_busy: false,
            creator_failed: false,
            dirty: false,
            generation: 0,
        }
    }
}

impl MachineIdentity {
    pub(super) fn refresh_personal_validators(&mut self, cx: &mut Context<Self>) {
        self.personal_validators.chain = Load::Loading;
        self.personal_validators.roster = Load::Loading;
        self.personal_validators.creator = Load::Loading;
        self.personal_validators.busy = false;
        self.personal_validators.creator_busy = false;
        self.personal_validators.generation = self.personal_validators.generation.wrapping_add(1);
        let generation = self.personal_validators.generation;
        // The chain, its roster and the creator are held by the store until the chain, the profile or the enclave
        // changes.
        let store = self.domains.store.clone();
        let chain = self.domains.runtime.spawn(async move {
            store
                .query_global(GlobalUnit::PersonalChain, "state", |requests| async move {
                    dispatch_read_personal_chain_state(&requests, ReadPersonalChainStateInput {}).await
                })
                .await
                .map(|output| output.state.clone())
        });
        cx.spawn(async move |weak, app| {
            let result = chain.await;
            let _ = weak.update(app, |page, cx| {
                if page.personal_validators.generation != generation {
                    return;
                }
                page.personal_validators.chain = match result {
                    Ok(Ok(state)) => Load::Ready(state),
                    _ => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();

        let store = self.domains.store.clone();
        let roster = self.domains.runtime.spawn(async move {
            store
                .query_global(GlobalUnit::PersonalChain, "validators", |requests| async move {
                    dispatch_read_personal_validators(&requests, ReadPersonalValidatorsInput {}).await
                })
                .await
                .map(|output| output.roster.clone())
        });
        cx.spawn(async move |weak, app| {
            let result = roster.await;
            let _ = weak.update(app, |page, cx| {
                if page.personal_validators.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(roster)) => {
                        if !page.personal_validators.dirty {
                            page.personal_validators.total = roster.total;
                            page.personal_validators.draft = roster
                                .validators
                                .iter()
                                .filter_map(|weight| {
                                    u32::try_from(weight.parts)
                                        .ok()
                                        .map(|parts| (weight.machine, parts))
                                })
                                .collect();
                        }
                        page.personal_validators.roster = Load::Ready(roster);
                    }
                    _ => page.personal_validators.roster = Load::Failed,
                }
                cx.notify();
            });
        })
        .detach();

        if let Some(enclave) = self.domains.enclave.clone() {
            let store = self.domains.store.clone();
            let creator = self.domains.runtime.spawn(async move {
                store
                    .query_global(GlobalUnit::Enclave, "creator", |_| async move {
                        enclave
                            .read_creator_descriptor_state(ReadCreatorDescriptorStateInput {})
                            .await
                    })
                    .await
                    .map(|output| output.state.clone())
            });
            cx.spawn(async move |weak, app| {
                let result = creator.await;
                let _ = weak.update(app, |page, cx| {
                    if page.personal_validators.generation != generation {
                        return;
                    }
                    page.personal_validators.creator = match result {
                        Ok(Ok(state)) => Load::Ready(state),
                        _ => Load::Failed,
                    };
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.personal_validators.creator = Load::Failed;
        }
    }

    fn add_validator(&mut self, machine: MachineId, cx: &mut Context<Self>) {
        if !self
            .personal_validators
            .draft
            .iter()
            .any(|(current, _)| *current == machine)
        {
            self.personal_validators.draft.push((machine, 1));
            self.personal_validators.update = None;
            self.personal_validators.dirty = true;
            cx.notify();
        }
    }

    fn remove_validator(&mut self, machine: MachineId, cx: &mut Context<Self>) {
        self.personal_validators
            .draft
            .retain(|(current, _)| *current != machine);
        self.personal_validators.update = None;
        self.personal_validators.dirty = true;
        cx.notify();
    }

    fn adjust_validator_parts(&mut self, machine: MachineId, delta: i8, cx: &mut Context<Self>) {
        if let Some((_, parts)) = self
            .personal_validators
            .draft
            .iter_mut()
            .find(|(current, _)| *current == machine)
        {
            *parts = if delta > 0 {
                parts.saturating_add(u32::from(delta as u8))
            } else {
                parts.saturating_sub(u32::from(delta.unsigned_abs())).max(1)
            };
            self.personal_validators.update = None;
            self.personal_validators.dirty = true;
            cx.notify();
        }
    }

    fn adjust_validator_total(&mut self, delta: i8, cx: &mut Context<Self>) {
        self.personal_validators.total = if delta > 0 {
            self.personal_validators
                .total
                .saturating_add(u64::from(delta as u8))
        } else {
            self.personal_validators
                .total
                .saturating_sub(u64::from(delta.unsigned_abs()))
        };
        self.personal_validators.update = None;
        self.personal_validators.dirty = true;
        cx.notify();
    }

    pub(super) fn apply_personal_validators(&mut self, cx: &mut Context<Self>) {
        let root_unlocked = matches!(
            &self.root,
            Load::Ready(RootSnapshot {
                status: RootStatus::Unlocked { .. },
                ..
            })
        );
        if self.personal_validators.busy
            || !root_unlocked
            || (self.personal_validators.draft.is_empty() && self.personal_validators.total != 0)
            || !matches!(
                &self.personal_validators.chain,
                Load::Ready(PersonalChainState::Hosted { .. })
            )
        {
            return;
        }
        self.personal_validators.busy = true;
        self.personal_validators.failed = false;
        let generation = self.personal_validators.generation;
        let machines = self.personal_validators.draft.clone();
        let total = self.personal_validators.total;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_personal_validators(&requests, SetPersonalValidatorsInput { machines, total }).await
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |page, cx| {
                if page.personal_validators.generation != generation {
                    return;
                }
                page.personal_validators.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        page.domains
                            .store
                            .invalidate_global(GlobalUnit::PersonalChain);
                        page.personal_validators.roster = Load::Ready(output.update.roster.clone());
                        page.personal_validators.dirty = output.update.power_status
                            != PersonalValidatorSubmissionState::Committed
                            || output.update.split_status != PersonalValidatorSubmissionState::Committed;
                        page.personal_validators.update = Some(output.update);
                        page.personal_validators.failed = false;
                    }
                    _ => page.personal_validators.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_personal_creator(&mut self, creator_machine: PublicKey, cx: &mut Context<Self>) {
        if self.personal_validators.creator_busy {
            return;
        }
        let Some(enclave) = self.domains.enclave.clone() else {
            self.personal_validators.creator_failed = true;
            cx.notify();
            return;
        };
        self.personal_validators.creator_busy = true;
        self.personal_validators.creator_failed = false;
        let generation = self.personal_validators.generation;
        let owner_user = self
            .domains
            .store
            .user_state()
            .and_then(Result::ok)
            .and_then(|state| state.public_id);
        let task = self.domains.runtime.spawn(async move {
            let owner_user = owner_user.ok_or(())?;
            enclave
                .select_personal_creator(SelectPersonalCreatorInput {
                    creator_machine,
                    owner_user,
                })
                .await
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |page, cx| {
                if page.personal_validators.generation != generation {
                    return;
                }
                page.personal_validators.creator_busy = false;
                if matches!(result, Ok(Ok(_))) {
                    // The enclave's broadcast may arrive after this; the new creator must show now.
                    page.domains.store.invalidate_global(GlobalUnit::Enclave);
                    page.refresh_personal_validators(cx);
                } else {
                    page.personal_validators.creator_failed = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_personal_validators(&mut self, cx: &mut Context<Self>) -> Div {
        let state = &self.personal_validators;
        let root_unlocked = matches!(
            &self.root,
            Load::Ready(RootSnapshot {
                status: RootStatus::Unlocked { .. },
                ..
            })
        );
        let chain_hosted = matches!(&state.chain, Load::Ready(PersonalChainState::Hosted { .. }));
        let can_edit = chain_hosted && root_unlocked;
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_header(labels::TITLE, cx))
            .child(labels::PURPOSE);

        match &state.chain {
            Load::Loading => panel = panel.child(profile_labels::LOADING),
            Load::Failed => {
                panel = panel.child(validator_read_failure(
                    "workshop-validator-chain-retry",
                    labels::CHAIN_UNAVAILABLE,
                    cx,
                ))
            }
            Load::Ready(PersonalChainState::Initializing) => panel = panel.child(labels::INITIALIZING),
            Load::Ready(PersonalChainState::Conflict) => panel = panel.child(labels::CONFLICT),
            Load::Ready(PersonalChainState::Pending { reason }) => {
                let message = match reason {
                    PersonalChainPendingReason::ServicesUnavailable => labels::SERVICES_UNAVAILABLE,
                    PersonalChainPendingReason::RootLocked => labels::ROOT_LOCKED,
                    PersonalChainPendingReason::AwaitingCreatorSelection => labels::CREATOR_SELECTION_PENDING,
                };
                panel = panel.child(message);
            }
            Load::Ready(PersonalChainState::Hosted { .. }) => {}
        }
        if chain_hosted
            && matches!(
                &self.root,
                Load::Ready(RootSnapshot {
                    status: RootStatus::Locked { .. }
                })
            )
        {
            panel = panel.child(labels::ROOT_LOCKED);
        }

        let selection_required = matches!(
            &state.creator,
            Load::Ready(CreatorDescriptorState::CreatorSelectionRequired)
        ) || matches!(
            &state.chain,
            Load::Ready(PersonalChainState::Pending {
                reason: PersonalChainPendingReason::AwaitingCreatorSelection
            })
        );
        match &state.creator {
            Load::Ready(CreatorDescriptorState::Conflict { .. }) => panel = panel.child(labels::CONFLICT),
            _ => {}
        }
        if selection_required {
            panel = panel.child(labels::BOOTSTRAP_REQUIRED);
            let creator_authorized = matches!(
                &self.root,
                Load::Ready(RootSnapshot {
                    status: RootStatus::Plaintext { .. } | RootStatus::Unlocked { .. },
                    ..
                })
            );
            if !creator_authorized {
                panel = panel.child(match &self.root {
                    Load::Ready(RootSnapshot {
                        status: RootStatus::Locked { .. },
                        ..
                    }) => labels::ROOT_LOCKED,
                    _ => labels::CREATOR_AUTHORITY_UNAVAILABLE,
                });
            }
            if let Load::Ready(certified) = &self.certified {
                for (index, binding) in certified.bindings.iter().enumerate() {
                    let key = binding.body.machine_key;
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(labels::machine(&full_hex(&key.0)))
                            .child(
                                Button::new(("myself-personal-creator", index))
                                    .text()
                                    .label(labels::SELECT_CREATOR)
                                    .disabled(state.creator_busy || !creator_authorized)
                                    .on_click(cx.listener(move |page, _, _, cx| page.select_personal_creator(key, cx))),
                            ),
                    );
                }
                if certified.bindings.is_empty() {
                    panel = panel.child(labels::NO_CERTIFIED_MACHINES);
                }
            } else if matches!(self.certified, Load::Failed) {
                panel = panel.child(profile_labels::TRUST_BRANCH_UNAVAILABLE);
            }
            if state.creator_failed {
                panel = panel.child(labels::CREATOR_FAILED);
            }
        }

        match &state.roster {
            Load::Loading => panel = panel.child(profile_labels::LOADING),
            Load::Failed if matches!(&state.chain, Load::Ready(PersonalChainState::Hosted { .. })) => {
                panel = panel.child(validator_read_failure(
                    "workshop-validator-roster-retry",
                    labels::ROSTER_UNAVAILABLE,
                    cx,
                ));
            }
            Load::Failed => {}
            Load::Ready(roster) => {
                panel = panel.child(labels::total(state.total));
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("myself-validator-total-down")
                                .text()
                                .label(labels::DECREASE)
                                .accessibility_label(labels::DECREASE_TOTAL)
                                .disabled(!can_edit || state.busy || state.total == 0)
                                .on_click(cx.listener(|page, _, _, cx| page.adjust_validator_total(-1, cx))),
                        )
                        .child(
                            Button::new("myself-validator-total-up")
                                .text()
                                .label(labels::INCREASE)
                                .accessibility_label(labels::INCREASE_TOTAL)
                                .disabled(!can_edit || state.busy)
                                .on_click(cx.listener(|page, _, _, cx| page.adjust_validator_total(1, cx))),
                        ),
                );
                let certified = match &self.certified {
                    Load::Ready(certified) => Some(&certified.bindings),
                    _ => None,
                };
                if let Some(certified) = certified {
                    if certified.is_empty() {
                        panel = panel.child(labels::NO_CERTIFIED_MACHINES);
                    }
                    for (index, binding) in certified.iter().enumerate() {
                        let key = binding.body.machine_key;
                        let machine = binding.body.machine;
                        let allocation = state.draft.iter().find(|(id, _)| *id == machine);
                        let effective = roster
                            .validators
                            .iter()
                            .find(|weight| weight.machine == machine)
                            .map_or(0, |weight| weight.effective_weight);
                        let mut row = div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(labels::machine(&full_hex(&key.0)))
                            .child(labels::effective_weight(effective));
                        if let Some(weight) = roster
                            .validators
                            .iter()
                            .find(|weight| weight.machine == machine)
                        {
                            row = row.child(validator_status(&weight.state));
                        }
                        if let Some((_, parts)) = allocation {
                            row = row
                                .child(labels::parts(u64::from(*parts)))
                                .child(
                                    Button::new(("myself-validator-parts-down", index))
                                        .text()
                                        .label(labels::DECREASE)
                                        .accessibility_label(labels::DECREASE_PARTS)
                                        .disabled(!can_edit || state.busy || *parts <= 1)
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.adjust_validator_parts(machine, -1, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("myself-validator-parts-up", index))
                                        .text()
                                        .label(labels::INCREASE)
                                        .accessibility_label(labels::INCREASE_PARTS)
                                        .disabled(!can_edit || state.busy)
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            page.adjust_validator_parts(machine, 1, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("myself-validator-remove", index))
                                        .text()
                                        .label(labels::REMOVE)
                                        .disabled(!can_edit || state.busy)
                                        .on_click(
                                            cx.listener(move |page, _, _, cx| page.remove_validator(machine, cx)),
                                        ),
                                );
                        } else {
                            row = row.child(
                                Button::new(("myself-validator-add", index))
                                    .text()
                                    .label(labels::ADD)
                                    .disabled(!can_edit || state.busy)
                                    .on_click(cx.listener(move |page, _, _, cx| page.add_validator(machine, cx))),
                            );
                        }
                        panel = panel.child(row);
                    }
                } else {
                    panel = panel.child(labels::ROSTER_UNAVAILABLE);
                }
                if state.draft.is_empty() {
                    panel = panel.child(labels::NO_VALIDATORS);
                }
                panel = panel.child(
                    Button::new("myself-apply-personal-validators")
                        .label(labels::APPLY)
                        .disabled(state.busy || (state.draft.is_empty() && state.total != 0) || !can_edit)
                        .on_click(cx.listener(|page, _, _, cx| page.apply_personal_validators(cx))),
                );
                if let Some(update) = &state.update {
                    panel = panel
                        .child(labels::submission_status(
                            labels::POWER_RECORD,
                            validator_status(&update.power_status),
                        ))
                        .child(labels::submission_status(
                            labels::SPLIT_RECORD,
                            validator_status(&update.split_status),
                        ));
                    if update.power_status == PersonalValidatorSubmissionState::Rejected
                        || update.split_status == PersonalValidatorSubmissionState::Rejected
                    {
                        panel = panel.child(labels::REJECTED);
                    }
                }
                if state.failed {
                    panel = panel.child(labels::UPDATE_FAILED);
                }
            }
        }
        panel
    }
}

fn validator_read_failure(id: &'static str, message: &'static str, cx: &mut Context<MachineIdentity>) -> Div {
    div().flex().items_center().gap_2().child(message).child(
        Button::new(id)
            .outline()
            .small()
            .label(profile_labels::RETRY)
            .on_click(cx.listener(|view, _, _, _| {
                view.domains
                    .store
                    .invalidate_global(GlobalUnit::PersonalChain)
            })),
    )
}

fn validator_status(status: &PersonalValidatorSubmissionState) -> &'static str {
    match status {
        PersonalValidatorSubmissionState::Absent => labels::ABSENT,
        PersonalValidatorSubmissionState::Admitted => labels::ADMITTED,
        PersonalValidatorSubmissionState::Committed => labels::COMMITTED,
        PersonalValidatorSubmissionState::Rejected => labels::REJECTED,
    }
}
