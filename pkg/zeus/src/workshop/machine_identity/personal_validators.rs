use aves::coordination::{MachineId, PublicKey};
use gpui::prelude::*;
use gpui::{Context, Div, DragMoveEvent, KeyDownEvent, Render, Window, div, px, relative};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};

use crate::components::Button;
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
    /// Each certified machine's share of voting power, in whole percent summing to 100.
    draft: Vec<(MachineId, u32)>,
    /// The split last read from the chain or sent to it; a different draft is an unapplied change.
    committed: Vec<(MachineId, u32)>,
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
            committed: Vec::new(),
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
        // Keep what is shown until the store answers, so a change never flashes the section back to loading.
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
                        page.personal_validators.roster = Load::Ready(roster);
                        page.sync_validator_draft();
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

    /// Shows the chain's committed split as whole percentages, unless an edit is still waiting on it.
    pub(super) fn sync_validator_draft(&mut self) {
        let (Load::Ready(roster), Load::Ready(certified)) = (&self.personal_validators.roster, &self.certified) else {
            return;
        };
        let parts = |machine: MachineId| {
            roster
                .validators
                .iter()
                .find(|weight| weight.machine == machine)
                .map_or(0, |weight| u128::from(weight.parts))
        };
        let sum: u128 = certified
            .bindings
            .iter()
            .map(|binding| parts(binding.body.machine))
            .sum();
        let mut chain: Vec<(MachineId, u32)> = certified
            .bindings
            .iter()
            .map(|binding| {
                let machine = binding.body.machine;
                (machine, (parts(machine) * 100).checked_div(sum).unwrap_or(0) as u32)
            })
            .collect();
        // Rounding goes to the largest share. With no split committed, this machine validates alone.
        let remainder = 100_u32.saturating_sub(chain.iter().map(|(_, share)| share).sum());
        let holder = if sum == 0 {
            chain
                .iter()
                .position(|(machine, _)| {
                    self.local
                        .as_ref()
                        .is_some_and(|(local, _)| *local == full_hex(&machine.0))
                })
                .unwrap_or(0)
        } else {
            (0..chain.len())
                .max_by_key(|index| chain[*index].1)
                .unwrap_or(0)
        };
        if let Some((_, share)) = chain.get_mut(holder) {
            *share += remainder;
        }
        let state = &mut self.personal_validators;
        if !state.dirty || chain == state.draft {
            state.draft = chain.clone();
            state.committed = chain;
            state.dirty = false;
        }
    }

    /// Moves power between the two machines either side of one divider; `fraction` is its place along the bar.
    fn move_validator_boundary(&mut self, index: usize, fraction: f32, cx: &mut Context<Self>) {
        let state = &mut self.personal_validators;
        if index + 1 >= state.draft.len() {
            return;
        }
        let before: u32 = state.draft[..index].iter().map(|(_, share)| share).sum();
        let pair = state.draft[index].1 + state.draft[index + 1].1;
        let target = ((fraction.clamp(0.0, 1.0) * 100.0).round() as u32).clamp(before, before + pair);
        let share = target - before;
        if state.draft[index].1 == share {
            return;
        }
        state.draft[index].1 = share;
        state.draft[index + 1].1 = pair - share;
        state.update = None;
        state.failed = false;
        state.dirty = true;
        cx.notify();
    }

    fn apply_personal_validators(&mut self, cx: &mut Context<Self>) {
        let root_unlocked = matches!(
            &self.root,
            Load::Ready(RootSnapshot {
                status: RootStatus::Unlocked { .. },
                ..
            })
        );
        if self.personal_validators.busy
            || !root_unlocked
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
        let draft = self.personal_validators.draft.clone();
        // Shares are whole percentages of a total of 100, so each machine's weight is its share.
        let machines = draft
            .iter()
            .copied()
            .filter(|(_, share)| *share > 0)
            .collect();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_personal_validators(&requests, SetPersonalValidatorsInput { machines, total: 100 }).await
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
                        let settled = |status: &PersonalValidatorSubmissionState| {
                            matches!(
                                status,
                                PersonalValidatorSubmissionState::Committed
                                    | PersonalValidatorSubmissionState::Rejected
                            )
                        };
                        // An edit the chain hasn't settled keeps its place until the chain shows it.
                        page.personal_validators.dirty =
                            !settled(&output.update.power_status) || !settled(&output.update.split_status);
                        page.personal_validators.committed = draft;
                        page.personal_validators.update = Some(output.update);
                        page.personal_validators.failed = false;
                        page.sync_validator_draft();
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
        let mut panel = div().w_full().flex().flex_col().gap(px(12.0));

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
        if let Load::Ready(CreatorDescriptorState::Conflict { .. }) = &state.creator {
            panel = panel.child(labels::CONFLICT);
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
                            .child(self.machine_name(&key.0))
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
            Load::Failed if chain_hosted => {
                panel = panel.child(validator_read_failure(
                    "workshop-validator-roster-retry",
                    labels::ROSTER_UNAVAILABLE,
                    cx,
                ));
            }
            Load::Failed => {}
            Load::Ready(_) if state.draft.is_empty() => {
                panel = panel.child(match &self.certified {
                    Load::Failed => labels::ROSTER_UNAVAILABLE,
                    _ => labels::NO_CERTIFIED_MACHINES,
                });
            }
            Load::Ready(_) => {
                let theme = cx.theme();
                let muted = theme.muted_foreground;
                let (track, thumb, focused) = (theme.border, theme.foreground, theme.blue);
                let palette = [
                    theme.blue,
                    theme.green,
                    theme.magenta,
                    theme.yellow,
                    theme.cyan,
                    theme.red,
                ];
                let color = |index: usize| palette[index % palette.len()];
                let mut legend = div().flex().flex_wrap().items_center().gap(px(20.0));
                let mut bar = div()
                    .id("validator-power")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(14.0))
                    .flex()
                    .rounded(px(4.0))
                    .bg(track);
                for (index, (machine, share)) in state.draft.iter().enumerate() {
                    legend = legend.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(10.0)).rounded_full().bg(color(index)))
                            .child(self.machine_name(&machine.0))
                            .child(div().text_color(muted).child(labels::share(*share))),
                    );
                    bar = bar.child(
                        div()
                            .h_full()
                            .w(relative(*share as f32 / 100.0))
                            .bg(color(index)),
                    );
                }
                if can_edit && !state.busy {
                    let mut boundary = 0;
                    for (index, (_, share)) in state.draft.iter().enumerate().take(state.draft.len() - 1) {
                        boundary += share;
                        bar = bar.child(
                            div()
                                .id(("validator-power-handle", index))
                                .absolute()
                                .top(px(-5.0))
                                .left(relative(boundary as f32 / 100.0))
                                .ml(px(-5.0))
                                .w(px(10.0))
                                .h(px(24.0))
                                .rounded(px(3.0))
                                .bg(thumb)
                                .cursor_col_resize()
                                .focusable()
                                .tab_index(0)
                                .focus(move |style| style.bg(focused))
                                .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                                    let step = match event.keystroke.key.as_str() {
                                        "left" => -1.0,
                                        "right" => 1.0,
                                        _ => return,
                                    };
                                    page.move_validator_boundary(index, (boundary as f32 + step) / 100.0, cx);
                                    cx.stop_propagation();
                                }))
                                .on_drag(PowerHandle(index), |handle, _, _, cx| cx.new(|_| handle.clone())),
                        );
                    }
                    bar = bar.on_drag_move(cx.listener(|page, event: &DragMoveEvent<PowerHandle>, _, cx| {
                        let index = event.drag(cx).0;
                        let fraction = (event.event.position.x - event.bounds.origin.x) / event.bounds.size.width;
                        page.move_validator_boundary(index, fraction, cx);
                    }));
                }
                let changed = state.draft != state.committed;
                panel = panel.child(div().flex().py(px(6.0)).child(bar)).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .min_h(px(28.0))
                        .child(legend)
                        .when(changed && can_edit, |row| {
                            row.child(
                                div().flex_shrink_0().child(
                                    Button::new("myself-apply-personal-validators")
                                        .primary()
                                        .small()
                                        .label(labels::APPLY)
                                        .disabled(state.busy)
                                        .on_click(cx.listener(|page, _, _, cx| page.apply_personal_validators(cx))),
                                ),
                            )
                        }),
                );
                if let Some(update) = &state.update {
                    if update.power_status == PersonalValidatorSubmissionState::Rejected
                        || update.split_status == PersonalValidatorSubmissionState::Rejected
                    {
                        panel = panel.child(labels::REJECTED);
                    } else if state.dirty {
                        panel = panel.child(div().text_color(muted).child(labels::PENDING));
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

/// The divider between two machines' shares while it is dragged; it draws nothing of its own.
#[derive(Clone)]
struct PowerHandle(usize);

impl Render for PowerHandle {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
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
