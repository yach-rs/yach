use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use aves::coordination::{MachineBound, SignedBody};
use aves::machine::MachineStatus;
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, FocusHandle, Image, ImageFormat, IntoElement, ObjectFit,
    PathPromptOptions, Render, Stateful, Subscription, Window, div, img, px,
};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};

use crate::application::shell::services::DomainServices;
use crate::application::theme::{mono_text, page_heading, section_heading, ticket_heading};
use crate::components::layout::PAGE_GUTTER;
use crate::labels::celebration as celebration_labels;
use crate::labels::profile as labels;
use crate::labels::profile::full_hex;
use crate::profile::all_bills::AllBills;
use crate::profile::rotation::{RotationCompleted, open_rotation_dialog, rotation_availability};
use hades::enclave::{RootMechanism, RootMechanismKind, RootStatus};
use hades::user::{Bill, SetLocalAvatarInput, UserState};
use hermes::{GlobalUnit, UserUnit};
use {
    crate::components::Button, crate::components::WindowExt as _, crate::components::bill_art_path,
    crate::components::machine_row::stored_certified_machines, crate::components::machine_row::stored_machine_status,
    crate::components::machine_row::stored_root_state, crate::components::machine_row::stored_sonya_key,
    crate::components::project_store::ProjectStore,
};

// Phosphor regular SVG icons are distributed under the MIT license:
// Copyright (c) 2023 Phosphor Icons
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
// GPUI tints the SVG alpha masks from Icon::text_color; it ignores currentColor.
const DESKTOP_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M208,40H48A24,24,0,0,0,24,64V176a24,24,0,0,0,24,24h72v16H96a8,8,0,0,0,0,16h64a8,8,0,0,0,0-16H136V200h72a24,24,0,0,0,24-24V64A24,24,0,0,0,208,40ZM48,56H208a8,8,0,0,1,8,8v80H40V64A8,8,0,0,1,48,56ZM208,184H48a8,8,0,0,1-8-8V160H216v16A8,8,0,0,1,208,184Z"/></svg>"##;
const LOCK_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M208,80H176V56a48,48,0,0,0-96,0V80H48A16,16,0,0,0,32,96V208a16,16,0,0,0,16,16H208a16,16,0,0,0,16-16V96A16,16,0,0,0,208,80ZM96,56a32,32,0,0,1,64,0V80H96ZM208,208H48V96H208V208Zm-68-56a12,12,0,1,1-12-12A12,12,0,0,1,140,152Z"/></svg>"##;
const LOCK_OPEN_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M208,80H96V56a32,32,0,0,1,32-32c15.37,0,29.2,11,32.16,25.59a8,8,0,0,0,15.68-3.18C171.32,24.15,151.2,8,128,8A48.05,48.05,0,0,0,80,56V80H48A16,16,0,0,0,32,96V208a16,16,0,0,0,16,16H208a16,16,0,0,0,16-16V96A16,16,0,0,0,208,80Zm0,128H48V96H208V208Zm-68-56a12,12,0,1,1-12-12A12,12,0,0,1,140,152Z"/></svg>"##;
const PLUS_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M224,128a8,8,0,0,1-8,8H136v80a8,8,0,0,1-16,0V136H40a8,8,0,0,1,0-16h80V40a8,8,0,0,1,16,0v80h80A8,8,0,0,1,224,128Z"/></svg>"##;

#[derive(Clone)]
enum Load<T> {
    Loading,
    Ready(T),
    Failed,
}

#[derive(Clone)]
struct RootSnapshot {
    status: RootStatus,
    mechanisms: Vec<RootMechanism>,
}

#[derive(Clone)]
struct CertifiedSnapshot {
    bindings: Vec<SignedBody<MachineBound>>,
}

pub(crate) enum MyselfEvent {
    /// The sheet's Close button.
    Close,
    OpenMachines,
}

/// Retained personal profile with independently authoritative data sources.
pub(crate) struct MyselfPage {
    identity_keys: Option<Entity<super::identity::IdentityArea>>,
    domains: DomainServices,
    user: Load<UserState>,
    avatar: Load<Option<Arc<Image>>>,
    avatar_error: bool,
    avatar_busy: bool,
    root: Load<RootSnapshot>,
    certified: Load<CertifiedSnapshot>,
    sonya: Load<[u8; 32]>,
    machine: Load<MachineStatus>,
    generation: u64,
    focus_handle: FocusHandle,
    _store_watches: [Option<Subscription>; 2],
    _user_watches: [Option<Subscription>; 2],
    _rotation_watch: Option<Subscription>,
    /// The album, created the first time All Bills is opened and shown in place of the profile.
    all_bills: Option<Entity<AllBills>>,
    bills_open: bool,
}

impl EventEmitter<MyselfEvent> for MyselfPage {}

impl MyselfPage {
    /// Takes keyboard focus when the sheet opens, so Escape reaches the overlay owner; the sheet opens on the profile.
    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut gpui::App) {
        self.bills_open = false;
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn open_identity_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        if let Some(keys) = &self.identity_keys {
            keys.update(cx, |keys, cx| keys.reset(window, cx));
        } else if let Some(service) = self.domains.enclave.clone() {
            self.identity_keys = Some(super::identity::view(
                cx,
                &self.domains.runtime,
                self.domains.clone(),
                super::identity::IdentityServices {
                    service,
                    project: self.domains.project.clone(),
                },
            ));
        }
        if let Some(keys) = self.identity_keys.clone() {
            window.open_dialog(cx, move |dialog, window, _| {
                let viewport = window.viewport_size();
                dialog
                    .title(crate::labels::identity::KEY_TITLE)
                    .centered()
                    .w((viewport.width - px(48.0)).min(px(560.0)))
                    .child(
                        div()
                            .id("identity-key-body")
                            .max_h(viewport.height * 0.7)
                            .overflow_y_scroll()
                            .child(keys.clone()),
                    )
            });
        }
    }

    pub(crate) fn clear_identity_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(keys) = &self.identity_keys {
            keys.update(cx, |keys, cx| keys.clear_inputs(window, cx));
        }
        cx.notify();
    }

    /// Shows All Bills inside the sheet.
    fn open_bills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.all_bills.is_none() {
            let domains = self.domains.clone();
            self.all_bills = Some(cx.new(|cx| AllBills::new(domains, window, cx)));
        }
        self.bills_open = true;
        cx.notify();
    }

    pub(crate) fn new(domains: DomainServices, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watches = [
            ProjectStore::watch_global(GlobalUnit::Machine, cx, |page: &mut Self, cx| page.refresh(cx)),
            ProjectStore::watch_global(GlobalUnit::Enclave, cx, |page: &mut Self, cx| page.refresh(cx)),
        ];
        let mut page = Self {
            identity_keys: None,
            domains,
            user: Load::Loading,
            avatar: Load::Loading,
            avatar_error: false,
            avatar_busy: false,
            root: Load::Loading,
            certified: Load::Loading,
            sonya: Load::Loading,
            machine: Load::Loading,
            generation: 0,
            focus_handle: cx.focus_handle(),
            _store_watches: watches,
            // The profile and avatar come from the store; a profile change can change the certified machines.
            _user_watches: [
                ProjectStore::watch_user(UserUnit::State, cx, |page: &mut Self, cx| page.refresh(cx)),
                ProjectStore::watch_user(UserUnit::Avatar, cx, |page: &mut Self, cx| page.sync_avatar(cx)),
            ],
            _rotation_watch: None,
            all_bills: None,
            bills_open: false,
        };
        page.refresh(cx);
        page
    }

    /// Re-reads every profile source; each result remains isolated from other failures.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.sync_avatar(cx);
        let held_user = self.domains.store.user_state();
        self.user = match &held_user {
            None => Load::Loading,
            Some(Ok(state)) => Load::Ready(state.as_ref().clone()),
            Some(Err(())) => Load::Failed,
        };
        let expected_user = held_user
            .and_then(Result::ok)
            .and_then(|state| state.public_id);
        self.root = Load::Loading;
        self.certified = Load::Loading;
        self.sonya = Load::Loading;
        self.machine = Load::Loading;
        let domains = self.domains.clone();
        // Each part is held by the store until a machine, enclave or profile change.
        let task = domains.runtime.clone().spawn(async move {
            let root = stored_root_state(&domains)
                .await
                .map(|(status, mechanisms)| RootSnapshot { status, mechanisms });
            let sonya = stored_sonya_key(&domains).await;
            let machine = stored_machine_status(&domains).await;
            let certified = match expected_user {
                Some(expected_user) => stored_certified_machines(&domains, expected_user)
                    .await
                    .map(|bindings| CertifiedSnapshot { bindings }),
                None => Err(()),
            };
            (root, certified, sonya, machine)
        });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |page, cx| {
                if page.generation != generation {
                    return;
                }
                match result {
                    Ok((root, certified, sonya, machine)) => {
                        page.root = root.map_or(Load::Failed, Load::Ready);
                        page.certified = certified.map_or(Load::Failed, Load::Ready);
                        page.sonya = sonya.map_or(Load::Failed, Load::Ready);
                        page.machine = machine.map_or(Load::Failed, Load::Ready);
                    }
                    Err(_) => {
                        page.root = Load::Failed;
                        page.certified = Load::Failed;
                        page.sonya = Load::Failed;
                        page.machine = Load::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes the avatar the store holds now.
    fn sync_avatar(&mut self, cx: &mut Context<Self>) {
        self.avatar = match self.domains.store.avatar() {
            None => Load::Loading,
            Some(Ok(avatar)) => Load::Ready(
                avatar
                    .as_ref()
                    .clone()
                    .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes))),
            ),
            Some(Err(())) => Load::Failed,
        };
        cx.notify();
    }

    fn open_rotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Load::Ready(root), Some(service)) = (&self.root, self.domains.enclave.clone()) else {
            return;
        };
        if let Ok(dialog) = open_rotation_dialog(
            root.status,
            root.mechanisms.clone(),
            false,
            service,
            self.domains.runtime.clone(),
            window,
            cx,
        ) {
            self._rotation_watch = Some(cx.subscribe(&dialog, |page, _, _: &RotationCompleted, cx| {
                page.domains.store.invalidate_global(GlobalUnit::Enclave);
                page.refresh(cx)
            }));
        }
    }

    fn choose_avatar(&mut self, cx: &mut Context<Self>) {
        if self.avatar_busy {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(labels::CHANGE_AVATAR.into()),
        });
        self.avatar_busy = true;
        let service = self.domains.user.clone();
        let runtime = self.domains.runtime.clone();
        cx.spawn(async move |weak, cx| {
            let selection = picker.await;
            let result = match selection {
                Ok(Ok(None)) => None,
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    Some(
                        runtime
                            .spawn(async move { service.set_local_avatar(SetLocalAvatarInput { path }).await })
                            .await,
                    )
                }
                _ => {
                    let _ = weak.update(cx, |page, cx| {
                        page.avatar_busy = false;
                        page.avatar_error = true;
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = weak.update(cx, |page, cx| {
                page.avatar_busy = false;
                if let Some(result) = result {
                    match result {
                        Ok(Ok(output)) => {
                            page.avatar = Load::Ready(
                                output
                                    .png
                                    .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes))),
                            );
                            page.avatar_error = false;
                        }
                        _ => page.avatar_error = true,
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn user_block(&self, cx: &mut Context<Self>) -> Div {
        let mut block = div().flex().items_center().gap(px(16.0));
        match &self.user {
            Load::Ready(state) => {
                let letter = state
                    .avatar_letter
                    .clone()
                    .unwrap_or_else(|| labels::AVATAR_UNAVAILABLE.to_owned());
                let provider = state
                    .first_touch
                    .selected_provider
                    .as_deref()
                    .unwrap_or(labels::PROVIDER_UNAVAILABLE);
                block = block
                    .child(
                        Button::new("myself-change-avatar")
                            .text()
                            .accessibility_label(labels::CHANGE_AVATAR)
                            .tooltip(labels::CHANGE_AVATAR)
                            .disabled(self.avatar_busy)
                            .on_click(cx.listener(|page, _, _, cx| page.choose_avatar(cx)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(80.0))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .bg(cx.theme().accent)
                                    .text_size(px(28.0))
                                    .child(match &self.avatar {
                                        Load::Ready(Some(image)) => {
                                            img(Arc::clone(image)).size(px(80.0)).into_any_element()
                                        }
                                        _ => div().child(letter).into_any_element(),
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(page_heading(
                                state
                                    .display_name
                                    .clone()
                                    .unwrap_or_else(|| labels::IDENTITY_UNAVAILABLE.to_owned()),
                            ))
                            .child(self.root_fingerprint(cx))
                            .child(labels::harness(provider)),
                    );
                if self.avatar_error {
                    block = block.child(labels::AVATAR_SAVE_FAILED);
                } else if matches!(&self.avatar, Load::Failed) {
                    block = block.child(labels::AVATAR_READ_FAILED);
                }
            }
            Load::Loading => block = block.child(labels::LOADING),
            Load::Failed => {
                block = block.child(labels::IDENTITY_READ_FAILED).child(
                    Button::new("myself-retry-user")
                        .outline()
                        .small()
                        .label(labels::RETRY)
                        .on_click(cx.listener(|page, _, _, _| page.domains.store.refresh_user(UserUnit::State))),
                );
            }
        }
        block
    }

    fn root_fingerprint(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.root {
            Load::Ready(root) => match root.status {
                RootStatus::Rootless => div().child(labels::ROOTLESS).into_any_element(),
                RootStatus::Plaintext { public_key }
                | RootStatus::Locked { public_key }
                | RootStatus::Unlocked { public_key } => div()
                    .child(mono_text(labels::root_fingerprint(&fingerprint(&public_key))))
                    .into_any_element(),
            },
            Load::Loading => div().child(labels::LOADING).into_any_element(),
            Load::Failed => div()
                .flex()
                .items_center()
                .gap_2()
                .child(labels::ROOT_READ_FAILED)
                .child(
                    Button::new("myself-retry-root")
                        .outline()
                        .small()
                        .label(labels::RETRY)
                        .on_click(
                            cx.listener(|page, _, _, _| page.domains.store.invalidate_global(GlobalUnit::Enclave)),
                        ),
                )
                .into_any_element(),
        }
    }

    fn bills_share(&self, cx: &mut Context<Self>) -> Div {
        let mut earned = match &self.user {
            Load::Ready(state) => state.bills.iter().enumerate().collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        earned.sort_by_key(|(index, bill)| (std::cmp::Reverse(bill.earned_at), std::cmp::Reverse(*index)));
        let mut stamps = div().flex().flex_wrap().items_center().gap(px(12.0));
        for (index, bill) in earned.iter().take(3) {
            stamps = stamps.child(bill_stamp(*index, bill, cx));
        }
        let count = match &self.user {
            Load::Ready(state) => state
                .bills
                .iter()
                .map(|bill| bill.number)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            _ => 0,
        };
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(16.0))
            .child(stamps)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(match &self.user {
                        Load::Ready(_) if count == 0 => labels::NO_BILLS_EARNED.to_owned(),
                        Load::Ready(_) => labels::bill_count(count),
                        Load::Loading => labels::BILLS_LOADING.to_owned(),
                        Load::Failed => labels::BILLS_READ_FAILED.to_owned(),
                    })
                    .child(
                        Button::new("myself-all-bills")
                            .text()
                            .label(labels::ALL_BILLS_LINK)
                            .on_click(cx.listener(|page, _, window, cx| page.open_bills(window, cx))),
                    ),
            )
    }

    fn machines(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let status = match &self.machine {
            Load::Ready(status) => status.clone(),
            Load::Loading => return div().child(labels::LOADING),
            Load::Failed => {
                return div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::MACHINES_READ_FAILED),
                    )
                    .child(
                        Button::new("myself-retry-machines")
                            .outline()
                            .small()
                            .label(labels::RETRY)
                            .on_click(
                                cx.listener(|page, _, _, _| page.domains.store.invalidate_global(GlobalUnit::Machine)),
                            ),
                    );
            }
        };
        let certified_bindings = match &self.certified {
            Load::Ready(value) => Some(value.bindings.as_slice()),
            _ => None,
        };
        let local_binding =
            certified_bindings.and_then(|bindings| find_binding(bindings, &status.inventory.local.machine_key));
        let available = (window.bounds().size.width.as_f32() - 168.0).max(0.0);
        let columns = (((available + 16.0) / 296.0) as usize).clamp(1, 3);
        let branch_width = ((available - (columns - 1) as f32 * 16.0) / columns as f32).min(360.0);
        let mut machine_branches = Vec::with_capacity(status.peers.admitted_remote_machines.len() + 1);
        machine_branches.push(machine_branch(
            machine_card(
                0,
                &status.inventory.local.name,
                true,
                &self.root,
                &self.sonya,
                local_binding,
                cx,
            ),
            trust_label(local_binding, &self.certified),
            branch_width,
            cx,
        ));
        for (index, key) in status.peers.admitted_remote_machines.iter().enumerate() {
            let binding = certified_bindings.and_then(|bindings| find_binding(bindings, key));
            machine_branches.push(machine_branch(
                machine_card(index + 1, key, false, &self.root, &self.sonya, binding, cx),
                trust_label(binding, &self.certified),
                branch_width,
                cx,
            ));
        }

        let count = machine_branches.len();
        let pair_fits = count <= 3 && (count as f32 * (branch_width + 16.0) + 180.0) <= available;
        let mut rail = div().flex().flex_col();
        if !pair_fits {
            let mut machine_rows = div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .pb(px(16.0))
                .border_l_1()
                .border_color(cx.theme().border);
            while !machine_branches.is_empty() {
                let end = machine_branches.len().min(columns);
                let row = machine_branches.drain(..end).collect();
                machine_rows = machine_rows.child(trust_row(row, true, false, branch_width, cx));
            }
            rail = rail
                .child(machine_rows)
                .child(trust_row(vec![pair_branch(cx)], false, true, branch_width, cx));
        } else {
            machine_branches.push(pair_branch(cx));
            rail = rail.child(trust_row(machine_branches, true, true, branch_width, cx));
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .when(matches!(self.certified, Load::Failed), |section| {
                section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(labels::TRUST_BRANCH_UNAVAILABLE),
                        )
                        .child(
                            Button::new("myself-retry-trust")
                                .outline()
                                .small()
                                .label(labels::RETRY)
                                .on_click(cx.listener(|page, _, _, _| {
                                    page.domains.store.invalidate_global(GlobalUnit::Enclave);
                                })),
                        ),
                )
            })
            .child(
                div()
                    .w(px(1.0))
                    .h(px(48.0))
                    .ml(px(40.0))
                    .bg(cx.theme().border),
            )
            .child(div().pl(px(40.0)).child(rail))
    }
}

fn trust_label(binding: Option<&SignedBody<MachineBound>>, state: &Load<CertifiedSnapshot>) -> Option<&'static str> {
    match (binding, state) {
        (Some(_), _) => Some(labels::CERTIFIED),
        (_, Load::Loading) => Some(labels::LOADING),
        (_, Load::Failed) => None,
        (_, Load::Ready(_)) => Some(labels::NOT_CERTIFIED),
    }
}

fn machine_branch(card: impl IntoElement, label: Option<&'static str>, width: f32, cx: &Context<MyselfPage>) -> Div {
    div()
        .w(px(width))
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .h(px(16.0))
                .w(px(1.0))
                .border_l_1()
                .border_color(cx.theme().border),
        )
        .children(label.map(|label| {
            div()
                .text_color(cx.theme().muted_foreground)
                .text_size(px(11.0))
                .child(label)
        }))
        .child(card)
}

fn trust_row(branches: Vec<Div>, centered: bool, ends_in_pair: bool, width: f32, cx: &Context<MyselfPage>) -> Div {
    let row = div()
        .relative()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(16.0))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right(px(if ends_in_pair { 90.0 } else { width / 2.0 }))
                .h(px(1.0))
                .bg(cx.theme().border),
        )
        .children(branches);
    if centered {
        div()
            .w_full()
            .flex()
            .child(div().flex_1().border_t_1().border_color(cx.theme().border))
            .child(row)
            .child(div().flex_1())
    } else {
        div().w_full().flex().child(row)
    }
}

fn pair_branch(cx: &mut Context<MyselfPage>) -> Div {
    div()
        .w(px(180.0))
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .h(px(16.0))
                .w(px(1.0))
                .border_l_1()
                .border_dashed()
                .border_color(cx.theme().border),
        )
        .child(div().h(px(16.0)))
        .child(
            div()
                .w(px(170.0))
                .h(px(120.0))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_between()
                        .children((0..15).map(|_| div().w(px(6.0)).h(px(1.0)).bg(cx.theme().border))),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_between()
                        .children((0..15).map(|_| div().w(px(6.0)).h(px(1.0)).bg(cx.theme().border))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .children((0..10).map(|_| div().w(px(1.0)).h(px(6.0)).bg(cx.theme().border))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .children((0..10).map(|_| div().w(px(1.0)).h(px(6.0)).bg(cx.theme().border))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::default()
                                .data(PLUS_ICON)
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            Button::new("myself-pair-machine")
                                .text()
                                .label(labels::PAIR_MACHINE)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(MyselfEvent::OpenMachines))),
                        ),
                ),
        )
}

impl Render for MyselfPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bills = self.all_bills.clone().filter(|_| self.bills_open);
        // Wide windows keep the Bills beside the identity; below the width where they would wrap under it, they
        // move to the bottom of the sheet.
        let inline = window.bounds().size.width.as_f32() >= BILLS_INLINE_MIN_WIDTH;
        let body = match bills {
            Some(bills) => div().w_full().child(bills),
            None => {
                let identity = if inline {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(24.0))
                        .child(div().flex_1().min_w_0().child(self.user_block(cx)))
                        .child(div().flex_shrink_0().child(self.bills_share(cx)))
                } else {
                    self.user_block(cx)
                };
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(28.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(identity)
                            .child(self.machines(window, cx)),
                    )
                    .child(rotation_footer(self, cx))
                    .children((!inline).then(|| self.bills_share(cx)))
            }
        };
        // A full-screen sheet, framed like Settings and Keyboard Shortcuts.
        let close = Button::new("myself-close")
            .text()
            .label(labels::CLOSE_WITH_ESCAPE)
            .rounded(px(2.0))
            .min_h(px(32.0))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(MyselfEvent::Close)));
        let back = self.bills_open.then(|| {
            Button::new("myself-back")
                .text()
                .label(labels::BACK_TO_MYSELF)
                .on_click(cx.listener(|page, _, window, cx| {
                    page.bills_open = false;
                    page.clear_identity_inputs(window, cx);
                }))
        });
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .mb(px(24.0))
            .child(div().children(back))
            .child(close);
        div()
            .id("myself-overlay")
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .p(px(PAGE_GUTTER))
            .track_focus(&self.focus_handle)
            .child(header)
            .child(
                div()
                    .id("myself-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

fn machine_card(
    index: usize,
    name: &str,
    local: bool,
    root: &Load<RootSnapshot>,
    sonya: &Load<[u8; 32]>,
    binding: Option<&SignedBody<MachineBound>>,
    cx: &mut Context<MyselfPage>,
) -> Stateful<Div> {
    let state_line = if local {
        let locked = matches!(
            root,
            Load::Ready(RootSnapshot {
                status: RootStatus::Locked { .. },
                ..
            })
        );
        if matches!(
            root,
            Load::Ready(RootSnapshot {
                status: RootStatus::Unlocked { .. } | RootStatus::Plaintext { .. },
                ..
            })
        ) {
            labels::UNLOCKED_HERE
        } else if locked {
            labels::LOCKED_HERE
        } else {
            labels::ROOT_STATE_UNREPORTED
        }
    } else {
        labels::ROOT_STATE_UNREPORTED
    };
    let header = div()
        .id(("myself-machine-card", index))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(4.0))
        .p(px(12.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(
                    Icon::default()
                        .data(DESKTOP_ICON)
                        .with_size(px(32.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().min_w_0().truncate().child(if local {
                            section_heading(name.to_owned()).into_any_element()
                        } else {
                            mono_text(name.to_owned()).into_any_element()
                        }))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .flex()
                                .flex_col()
                                .child(if local {
                                    labels::THIS_MACHINE
                                } else {
                                    labels::LIVENESS_UNAVAILABLE
                                })
                                .when(
                                    !local
                                        || matches!(
                                            root,
                                            Load::Ready(RootSnapshot {
                                                status: RootStatus::Plaintext { .. }
                                                    | RootStatus::Unlocked { .. }
                                                    | RootStatus::Locked { .. },
                                                ..
                                            })
                                        ),
                                    |details| details.child(state_line),
                                ),
                        ),
                ),
        );
    div()
        .id(("myself-machine-group", index))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(header)
        .child(machine_stem(cx))
        .child(keys_box(local, root, sonya, binding, cx))
        .child(machine_stem(cx))
        .child(
            div()
                .border_1()
                .border_color(cx.theme().border)
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(ticket_heading(labels::CREDENTIALS))
                .child(
                    div()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt(px(6.0))
                        .child(labels::UNAVAILABLE),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::CREDENTIALS_UNAVAILABLE_REASON),
                ),
        )
}

fn machine_stem(cx: &Context<MyselfPage>) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .child(div().w(px(1.0)).h(px(20.0)).bg(cx.theme().border))
}

fn keys_box(
    local: bool,
    root: &Load<RootSnapshot>,
    sonya: &Load<[u8; 32]>,
    binding: Option<&SignedBody<MachineBound>>,
    cx: &mut Context<MyselfPage>,
) -> Div {
    let mut rows = div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border)
        .p(px(8.0))
        .child(ticket_heading(labels::KEYS))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mt(px(6.0))
                .py(px(4.0))
                .bg(cx.theme().muted)
                .text_color(cx.theme().muted_foreground)
                .child(key_authority(labels::AUTHORITY))
                .child(key_wrapping(labels::WRAPPING))
                .child(key_actions(labels::ACTIONS)),
        );
    if local {
        match root {
            Load::Ready(root) => {
                for (index, mechanism) in root.mechanisms.iter().enumerate() {
                    rows = rows.child(key_row(
                        index,
                        labels::YOU,
                        mechanism_name(mechanism),
                        matches!(root.status, RootStatus::Unlocked { .. }),
                        cx,
                    ));
                }
            }
            Load::Loading => rows = rows.child(labels::LOADING),
            Load::Failed => rows = rows.child(labels::ROOT_READ_FAILED),
        }
        rows = rows.child(agent_row(
            match sonya {
                Load::Ready(_) => labels::CERTIFIED_BY_YOU,
                Load::Loading => labels::LOADING,
                Load::Failed => labels::SONYA_KEY_UNAVAILABLE,
            },
            cx,
        ));
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    Button::new("myself-add-wrapping")
                        .text()
                        .label(labels::ADD_KEY_WRAPPING)
                        .on_click(cx.listener(|page, _, window, cx| page.open_identity_keys(window, cx))),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::ADD_KEY_WRAPPING_HINT),
                ),
        );
    } else {
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .py(px(4.0))
                        .child(key_authority(labels::YOU))
                        .child(key_wrapping(labels::UNAVAILABLE))
                        .child(key_actions(
                            Button::new("myself-rotate-remote-wrapping")
                                .text()
                                .label(labels::ROTATE)
                                .disabled(true),
                        )),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::WRAPPING_ROTATION_UNAVAILABLE),
                ),
        );
        if binding.is_some() {
            rows = rows.child(agent_row(labels::CERTIFIED_BY_YOU, cx));
        }
    }
    rows
}

fn key_authority(content: impl IntoElement) -> Div {
    div().w(px(80.0)).min_w(px(80.0)).child(content)
}

fn key_wrapping(content: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(content)
}

fn key_actions(content: impl IntoElement) -> Div {
    div().w(px(92.0)).min_w_0().child(content)
}

fn key_row(index: usize, authority: &'static str, wrapping: String, unlocked: bool, cx: &Context<MyselfPage>) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .border_t_1()
                .border_color(cx.theme().border)
                .py(px(4.0))
                .child(key_authority(
                    div()
                        .flex()
                        .gap(px(4.0))
                        .child(
                            Icon::default()
                                .data(if unlocked { LOCK_OPEN_ICON } else { LOCK_ICON })
                                .text_color(if unlocked {
                                    cx.theme().primary
                                } else {
                                    cx.theme().muted_foreground
                                }),
                        )
                        .child(div().min_w_0().truncate().child(authority)),
                ))
                .child(key_wrapping(wrapping))
                .child(key_actions(
                    Button::new(("myself-rotate-wrapping", index))
                        .text()
                        .label(labels::ROTATE)
                        .disabled(true),
                )),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(labels::WRAPPING_ROTATION_UNAVAILABLE),
        )
}

fn agent_row(wrapping: &'static str, cx: &Context<MyselfPage>) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .border_t_1()
                .border_color(cx.theme().border)
                .py(px(4.0))
                .child(key_authority(labels::SONYA))
                .child(key_wrapping(wrapping))
                .child(key_actions(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            Button::new("myself-revoke-sonya")
                                .text()
                                .label(labels::REVOKE)
                                .disabled(true),
                        )
                        .child(
                            Button::new("myself-rotate-sonya")
                                .text()
                                .label(labels::ROTATE)
                                .disabled(true),
                        ),
                )),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(labels::AGENT_KEY_ACTIONS_UNAVAILABLE),
        )
}

fn rotation_footer(page: &mut MyselfPage, cx: &mut Context<MyselfPage>) -> Div {
    let content = match &page.root {
        Load::Ready(root) if matches!(root.status, RootStatus::Rootless) => return div(),
        Load::Ready(root) => match rotation_availability(root.status, &root.mechanisms, false) {
            Ok(()) => div().child(
                Button::new("myself-rotate-root")
                    .text()
                    .label(labels::ROTATE_ROOT_KEY_LINK)
                    .on_click(cx.listener(|page, _, window, cx| page.open_rotation(window, cx))),
            ),
            Err(reason) => div()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    Button::new("myself-rotate-root-disabled")
                        .text()
                        .label(labels::ROTATE_ROOT_KEY_LINK)
                        .disabled(true),
                )
                .child(reason),
        },
        Load::Loading | Load::Failed => return div(),
    };
    div()
        .w_full()
        .flex()
        .justify_start()
        .border_t_1()
        .border_color(cx.theme().border)
        .pt(px(16.0))
        .child(content.text_color(cx.theme().muted_foreground))
}

fn mechanism_name(mechanism: &RootMechanism) -> String {
    labels::mechanism_name(&mechanism.label, mechanism.kind == RootMechanismKind::Password)
}

fn fingerprint(key: &[u8; 32]) -> String {
    let mut result = String::with_capacity(16);
    for byte in &key[..8] {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn find_binding<'a>(
    bindings: &'a [SignedBody<MachineBound>],
    machine_key: &str,
) -> Option<&'a SignedBody<MachineBound>> {
    bindings
        .iter()
        .find(|binding| full_hex(&binding.body.machine_key.0) == machine_key)
}

/// Window width below which the Bills would wrap under the identity, so they move to the bottom instead.
const BILLS_INLINE_MIN_WIDTH: f32 = 1280.0;

fn bill_stamp(index: usize, bill: &Bill, cx: &Context<MyselfPage>) -> Stateful<Div> {
    let path: PathBuf = bill_art_path(bill.scene());
    div()
        .id(("myself-bill", index))
        .relative()
        .w(px(112.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(cx.theme().foreground)
        .p(px(4.0))
        .child(
            img(path)
                .w(px(104.0))
                .h(px(68.0))
                .flex_none()
                .object_fit(ObjectFit::Cover),
        )
        .child(
            div()
                .w_full()
                .bg(cx.theme().foreground)
                .text_color(cx.theme().background)
                .text_center()
                .text_size(px(12.0))
                .child(celebration_labels::bill_number(bill.number)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .justify_between()
                .children((0..10).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
        )
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .justify_between()
                .children((0..10).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .flex()
                .flex_col()
                .justify_between()
                .children((0..8).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .flex()
                .flex_col()
                .justify_between()
                .children((0..8).map(|_| div().size(px(3.0)).rounded_full().bg(cx.theme().background))),
        )
}
