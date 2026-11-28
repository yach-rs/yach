//! Shared native machine rows for project Terrain, ticket Terrain and the project flyover.

use std::collections::BTreeMap;

use aves::auth::MachineIssuerId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::machine::{MachineStatus, OnlineState};
use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};

use crate::application::shell::services::DomainServices;
use crate::application::theme;
use crate::components::marks::{MarkState, entry_mark_state};
use crate::components::rail::{RailRow, rail_empty, rail_mark};
use crate::labels::project_view as labels;
use aves::coordination::{DomainId, MachineBound, PublicKey, SignedBody, UserId};
use hades::enclave::{
    ReadCertificateAnchorInput, ReadCertifiedMachinesInput, ReadRootStateInput, ReadSonyaPublicKeyInput, RootMechanism,
    RootStatus,
};
use hades::project::canvas::ProjectCanvasAvailability;
use hades::project::delegation::DelegationPhase;
use hades::project::{ProjectDirtyCount, ProjectRefComparison};
use hades::ticket::TicketDetail;
use hermes::GlobalUnit;

/// Independently read public certification and local Sonya key facts.
#[derive(Default)]
pub(crate) struct CertificationFacts {
    bindings: Option<Vec<(String, [u8; 32])>>,
    sonya: Option<[u8; 32]>,
    user_key: Option<[u8; 32]>,
}

/// Certification facts as the store holds them; each part is read only after an enclave or profile change.
pub(crate) async fn read_certification(domains: &DomainServices) -> CertificationFacts {
    let user = domains
        .store
        .user_state()
        .and_then(Result::ok)
        .and_then(|state| state.public_id);
    let bindings = match user {
        Some(expected_user) => stored_certified_machines(domains, expected_user)
            .await
            .ok()
            .map(|bindings| {
                bindings
                    .iter()
                    .map(|signed| (labels::key_hex(&signed.body.machine_key.0), signed.body.sonya_key.0))
                    .collect()
            }),
        None => None,
    };
    CertificationFacts {
        bindings,
        sonya: stored_sonya_key(domains).await.ok(),
        user_key: stored_anchor(domains)
            .await
            .ok()
            .map(|(public_key, _)| public_key.0),
    }
}

/// This machine's status, held by the store until a Machine broadcast.
pub(crate) async fn stored_machine_status(domains: &DomainServices) -> Result<MachineStatus, ()> {
    domains
        .store
        .query_global(GlobalUnit::Machine, "status", |requests| async move {
            dispatch_read_machine_status(&requests, ReadMachineStatusInput {}).await
        })
        .await
        .map(|output| output.status.clone())
        .map_err(|_| ())
}

/// Root custody and its unlock mechanisms, held by the store until an enclave broadcast.
pub(crate) async fn stored_root_state(domains: &DomainServices) -> Result<(RootStatus, Vec<RootMechanism>), ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "root", |_| async move {
            enclave
                .ok_or(())?
                .read_root_state(ReadRootStateInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| (output.status, output.mechanisms.clone()))
}

/// The user's certified machines, held by the store until an enclave or profile change.
pub(crate) async fn stored_certified_machines(
    domains: &DomainServices,
    expected_user: UserId,
) -> Result<Vec<SignedBody<MachineBound>>, ()> {
    let enclave = domains.enclave.clone();
    let key = ["certified:", &labels::key_hex(&expected_user.0)].concat();
    domains
        .store
        .query_global(GlobalUnit::Enclave, &key, |_| async move {
            enclave
                .ok_or(())?
                .read_certified_machines(ReadCertifiedMachinesInput { expected_user })
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| output.bindings.clone())
}

/// This machine's Sonya public key, held by the store until an enclave broadcast.
pub(crate) async fn stored_sonya_key(domains: &DomainServices) -> Result<[u8; 32], ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "sonya-key", |_| async move {
            enclave
                .ok_or(())?
                .read_sonya_public_key(ReadSonyaPublicKeyInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| output.public_key.0)
}

/// The certificate trust anchor, held by the store until an enclave broadcast.
pub(crate) async fn stored_anchor(domains: &DomainServices) -> Result<(PublicKey, DomainId), ()> {
    let enclave = domains.enclave.clone();
    domains
        .store
        .query_global(GlobalUnit::Enclave, "anchor", |_| async move {
            enclave
                .ok_or(())?
                .read_certificate_anchor(ReadCertificateAnchorInput {})
                .await
                .map_err(|_| ())
        })
        .await
        .map(|output| (output.public_key, output.domain))
}

fn certification_line(facts: &CertificationFacts, key: &str) -> &'static str {
    match &facts.bindings {
        Some(bindings) if bindings.iter().any(|(machine, _)| machine == key) => labels::CERTIFIED,
        Some(_) => labels::NOT_CERTIFIED,
        None => labels::CERTIFICATION_UNAVAILABLE,
    }
}

fn sonya_line(facts: &CertificationFacts, key: &str, local: bool) -> String {
    let sonya = if local {
        facts.sonya.as_ref()
    } else {
        facts.bindings.as_ref().and_then(|bindings| {
            bindings
                .iter()
                .find(|(machine, _)| machine == key)
                .map(|(_, key)| key)
        })
    };
    sonya.map_or_else(
        || labels::SONYA_KEY_UNAVAILABLE.to_owned(),
        |key| labels::sonya_key(&labels::key_hex(key)),
    )
}

/// Independent reads continue to work when a project has no local checkout.
pub(crate) async fn read_machine_facts(domains: &DomainServices) -> (Option<MachineStatus>, Option<RootStatus>) {
    let machine = stored_machine_status(domains).await.ok();
    let root = stored_root_state(domains)
        .await
        .ok()
        .map(|(status, _)| status);
    (machine, root)
}

/// Root custody line; an absent read is unavailable, never reported as rootless.
fn root_line(root: Option<&RootStatus>) -> &'static str {
    match root {
        None => labels::ROOT_UNAVAILABLE,
        Some(RootStatus::Rootless) => labels::ROOT_REMOTE,
        Some(RootStatus::Plaintext { .. }) => labels::ROOT_PLAINTEXT,
        Some(RootStatus::Locked { .. }) => labels::ROOT_LOCKED,
        Some(RootStatus::Unlocked { .. }) => labels::ROOT_UNLOCKED,
    }
}

/// Liveness is never inferred from trust; the engine reports it as unavailable.
pub(crate) fn reachability(status: &MachineStatus) -> &'static str {
    match status.peers.online {
        OnlineState::Unavailable => labels::terrain_sharing::NOT_CHECKED,
    }
}

/// The shared status mark for a machine's reachability.
pub(crate) fn reachability_mark(status: &MachineStatus) -> MarkState {
    match status.peers.online {
        OnlineState::Unavailable => MarkState::Unavailable,
    }
}

fn member_badge(badges: &[(String, bool)], key: &str) -> Option<&'static str> {
    badges
        .iter()
        .find(|(machine, _)| machine == key)
        .map(|(_, validator)| {
            if *validator {
                labels::terrain_sharing::VALIDATOR
            } else {
                labels::terrain_sharing::SHARING_ONLY
            }
        })
}

/// This machine's own facts, always shown first.
fn local_rows(status: &MachineStatus, root: Option<&RootStatus>, facts: &CertificationFacts) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labels::HERE)
        .child(labels::machine_fact(labels::MACHINE_NAME, &status.inventory.local.name))
        .child(labels::machine_fact(
            labels::MACHINE_KEY,
            &status.inventory.local.machine_key,
        ))
        .child(reachability(status))
        .child(certification_line(facts, &status.inventory.local.machine_key))
        .child(sonya_line(facts, &status.inventory.local.machine_key, true))
        .child(root_line(root))
        .child(known_key_rows(root, facts))
        .child(labels::PLACEMENT_UNAVAILABLE)
}

/// Machine inventory with recorded placements, optionally scoped to selected tickets.
pub(crate) fn machine_rows(
    status: Option<&MachineStatus>,
    root: Option<&RootStatus>,
    facts: &CertificationFacts,
    details: Option<&[Option<&TicketDetail>]>,
    move_here: Option<AnyElement>,
    cx: &App,
) -> Div {
    machine_rows_inner(status, root, facts, details, move_here, None, cx)
}

/// Machine inventory with committed collective roles when the project Terrain supplies them.
pub(crate) fn machine_rows_with_sharing(
    status: Option<&MachineStatus>,
    root: Option<&RootStatus>,
    facts: &CertificationFacts,
    details: Option<&[Option<&TicketDetail>]>,
    move_here: Option<AnyElement>,
    project: (&[(String, bool)], bool),
    cx: &App,
) -> Div {
    machine_rows_inner(status, root, facts, details, move_here, Some(project), cx)
}

fn identity_detail(id: String, text: String) -> impl gpui::IntoElement {
    let tooltip = text.clone();
    div()
        .id(ElementId::Name(id.into()))
        .min_w_0()
        .w_full()
        .truncate()
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(text)
}

fn machine_rows_inner(
    status: Option<&MachineStatus>,
    root: Option<&RootStatus>,
    facts: &CertificationFacts,
    details: Option<&[Option<&TicketDetail>]>,
    move_here: Option<AnyElement>,
    project: Option<(&[(String, bool)], bool)>,
    cx: &App,
) -> Div {
    let project_terrain = project.is_some();
    let (sharing_badges, show_details) = project.unwrap_or((&[], true));
    let mut groups: BTreeMap<Option<String>, Vec<Div>> = BTreeMap::new();
    let mut unavailable = false;
    if let Some(details) = details {
        for detail in details {
            let Some(detail) = detail else {
                unavailable = true;
                continue;
            };
            let Some(stages) = &detail.stages else {
                unavailable = true;
                continue;
            };
            for stage in stages {
                let title = labels::placed_stage(
                    &detail.view.ticket.title,
                    stage.stage_number,
                    stage.flow_name.as_deref(),
                );
                if project_terrain && !show_details && stage.delegation_id.is_none() {
                    // Project Machines: the shared rail row, its mark from the shared stage classifier.
                    let ticket = &detail.view.ticket;
                    let index = ticket
                        .entries
                        .iter()
                        .position(|entry| entry.stage_number == stage.stage_number);
                    let state = index.map_or(MarkState::Waiting, |index| {
                        entry_mark_state(
                            &ticket.entries[index].status,
                            detail.view.gates.get(index).and_then(Option::as_ref),
                        )
                    });
                    let fact = (ticket.current_stage == stage.stage_number).then(|| {
                        crate::labels::ticket::current_fact(
                            detail.view.current_fact.text,
                            detail.view.current_fact.instruction_uncertain,
                        )
                    });
                    let row = RailRow::new(
                        ElementId::Name(
                            ["machine-stage-", &ticket.id.0, "-", &stage.stage_number.to_string()]
                                .concat()
                                .into(),
                        ),
                        title,
                    )
                    .mark(state)
                    .spinning(state == MarkState::Running)
                    .meta(fact.unwrap_or_default())
                    .render(cx);
                    groups
                        .entry(stage.placement_machine.as_ref().map(ToString::to_string))
                        .or_default()
                        .push(div().pl(gpui::px(16.0)).child(row));
                    continue;
                }
                let mut row = div().flex().flex_col().gap_1().child(title);
                let mut evidence = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(stage.placement_machine.as_ref().map_or_else(
                        || labels::STAGE_LOCAL_DEFAULT.to_owned(),
                        |target| labels::stage_target(&target.to_string()),
                    ))
                    .child(labels::GATE_CONTROLLER_UNAVAILABLE);
                if let Some(base) = &stage.known_base_commit {
                    evidence = evidence.child(labels::stage_base(base));
                } else {
                    evidence = evidence.child(labels::STAGE_BASE_UNAVAILABLE);
                }
                if let Some(id) = stage.delegation_id {
                    let phase = delegation_line(stage.delegation_phase);
                    if project_terrain {
                        row = row.child(phase);
                        evidence = evidence.child(labels::delegation_id(&id.to_string()));
                    } else {
                        evidence = evidence
                            .child(labels::delegation_id(&id.to_string()))
                            .child(phase);
                    }
                    evidence = evidence.child(if stage.review_available == Some(true) {
                        labels::REVIEW_AVAILABLE
                    } else {
                        labels::REVIEW_UNAVAILABLE
                    });
                } else if project_terrain && detail.view.ticket.current_stage == stage.stage_number {
                    row = row.child(crate::labels::ticket::current_fact(
                        detail.view.current_fact.text,
                        detail.view.current_fact.instruction_uncertain,
                    ));
                }
                if show_details {
                    row = row.child(evidence);
                }
                if project_terrain {
                    row = row.border_b_1().border_color(cx.theme().border).py_2();
                }
                groups
                    .entry(stage.placement_machine.as_ref().map(ToString::to_string))
                    .or_default()
                    .push(row);
            }
        }
    }
    let mut body = div()
        .flex()
        .flex_col()
        .when(!project_terrain, |body| body.gap_3());
    if unavailable {
        body = body.child(rail_empty(labels::STAGES_UNAVAILABLE, cx));
    }
    if let Some(status) = status {
        let local_key = status.transport_identity.to_string();
        let mut local = if project_terrain {
            // The machine row: its name, "This machine" as a quiet tag, and its state on the right.
            div().flex().flex_col().gap_1().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(theme::ticket_heading(status.inventory.local.name.clone()))
                    .child(
                        div()
                            .px(gpui::px(6.0))
                            .rounded(cx.theme().semantic_tokens().radius.sm)
                            .bg(cx.theme().secondary)
                            .text_size(gpui::px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::HERE),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(rail_mark(reachability_mark(status), false, cx))
                            .child(reachability(status)),
                    ),
            )
        } else {
            local_rows(status, root, facts)
        };
        if let Some(stages) = groups.remove(&None) {
            local = local.children(stages);
        }
        if let Some(stages) = groups.remove(&Some(local_key)) {
            local = local.children(stages);
        }
        if project_terrain && show_details {
            let key = &status.inventory.local.machine_key;
            local = local
                .child(labels::PLACEMENT_UNAVAILABLE)
                .child(certification_line(facts, key))
                .child(root_line(root))
                .child(identity_detail(
                    "project-local-machine-key".to_owned(),
                    labels::machine_fact(labels::MACHINE_KEY, key),
                ))
                .child(identity_detail(
                    "project-local-sonya-key".to_owned(),
                    sonya_line(facts, key, true),
                ))
                .child(known_key_rows(root, facts));
        }
        // Project Machines draws machines and peers as one list of ruled rows; other surfaces keep boxes.
        let frame = |row: Div| {
            if project_terrain {
                row.py_3().border_b_1().border_color(cx.theme().border)
            } else {
                row.border_1().border_color(cx.theme().border).p_3()
            }
        };
        body = body.child(frame(local.children(move_here)));
        if !project_terrain {
            body = body.child(labels::admitted_peers(status.peers.admitted_remote_machines.len()));
        }
        if status.peers.admitted_remote_machines.is_empty() {
            body = body.child(rail_empty(labels::NO_ADMITTED_PEERS, cx));
        }
        for key in &status.peers.admitted_remote_machines {
            let mut peer = div().flex().flex_col().gap_1();
            if project_terrain {
                peer = peer.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .max_w(gpui::px(320.0))
                                .truncate()
                                .child(theme::mono_text(key.clone())),
                        )
                        .child(reachability(status)),
                );
            } else {
                peer = peer
                    .child(labels::machine_fact(labels::MACHINE_KEY, key))
                    .child(reachability(status))
                    .child(certification_line(facts, key))
                    .child(sonya_line(facts, key, false))
                    .child(labels::PLACEMENT_UNAVAILABLE);
            }
            if let Some(badge) = member_badge(sharing_badges, key) {
                peer = peer.child(badge);
            }
            let identity = key.parse::<MachineIssuerId>().ok().map(|id| id.to_string());
            if let Some(stages) = identity.and_then(|id| groups.remove(&Some(id))) {
                peer = peer.children(stages);
            }
            if project_terrain && show_details {
                peer = peer
                    .child(labels::PLACEMENT_UNAVAILABLE)
                    .child(certification_line(facts, key))
                    .child(identity_detail(
                        ["project-peer-machine-", key].concat(),
                        labels::machine_fact(labels::MACHINE_KEY, key),
                    ))
                    .child(identity_detail(
                        ["project-peer-sonya-", key].concat(),
                        sonya_line(facts, key, false),
                    ));
            }
            body = body.child(frame(peer));
        }
    } else {
        body = body
            .child(labels::MACHINE_STATUS_UNAVAILABLE)
            .child(root_line(root))
            .children(move_here);
    }
    for (target, stages) in groups {
        let heading = target
            .as_deref()
            .map_or_else(|| labels::DEFAULT_MACHINE_UNAVAILABLE.to_owned(), labels::stage_target);
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .border_1()
                .border_color(cx.theme().border)
                .p_3()
                .child(heading)
                .child(labels::TARGET_NOT_IN_INVENTORY)
                .children(stages),
        );
    }
    body
}

/// Repository hub facts read with the project canvas context; each absent fact stays unavailable.
#[derive(Clone)]
pub(crate) struct RepoFacts {
    pub(crate) dirty: ProjectDirtyCount,
    pub(crate) user_copy: ProjectRefComparison,
    pub(crate) pushers: ProjectCanvasAvailability,
    pub(crate) base: Option<String>,
    pub(crate) project_root: ProjectCanvasAvailability,
}

/// Compact project facts for Terrain and the degraded Manage view.
pub(crate) fn repo_summary(repo: Option<&RepoFacts>, cx: &App) -> Div {
    let repository = repo.map_or(labels::REPO_UNAVAILABLE, |repo| project_root_line(&repo.project_root));
    let delivery = repo.map_or(labels::PUSHER_UNAVAILABLE, |repo| pusher_line(&repo.pushers));
    // Drawn like the dashboard masthead's figures: a small muted label over its value.
    let figure = |label: &'static str, value: &'static str| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w(gpui::px(200.0))
            .child(
                div()
                    .text_size(gpui::px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(value)
    };
    div()
        .flex()
        .flex_wrap()
        .gap(gpui::px(40.0))
        .py_3()
        .child(figure(labels::REPO_HUB, repository))
        .child(figure(labels::DELIVERY_PORTS, delivery))
}

fn dirty_line(dirty: &ProjectDirtyCount) -> String {
    match dirty {
        ProjectDirtyCount::Available { files } => labels::dirty_files(*files),
        ProjectDirtyCount::Truncated { at_least } => labels::dirty_at_least(*at_least),
        ProjectDirtyCount::Unavailable => labels::DIRTY_UNAVAILABLE.to_owned(),
    }
}

fn comparison_line(comparison: &ProjectRefComparison) -> String {
    match comparison {
        ProjectRefComparison::Available { ahead, behind } => labels::comparison_counts(*ahead, *behind),
        ProjectRefComparison::UnbornHead => labels::COMPARISON_UNBORN.to_owned(),
        ProjectRefComparison::MissingRef => labels::COMPARISON_MISSING_REF.to_owned(),
        ProjectRefComparison::Truncated => labels::COMPARISON_TRUNCATED.to_owned(),
        ProjectRefComparison::BaseUnavailable => labels::COMPARISON_BASE_UNAVAILABLE.to_owned(),
        ProjectRefComparison::BaseMissing => labels::COMPARISON_BASE_MISSING.to_owned(),
    }
}

fn pusher_line(pushers: &ProjectCanvasAvailability) -> &'static str {
    match pushers {
        ProjectCanvasAvailability::Available => labels::PUSHER_AVAILABLE,
        ProjectCanvasAvailability::Invalid => labels::PUSHER_INVALID,
        ProjectCanvasAvailability::NotChosen => labels::PUSHER_NOT_CHOSEN,
        ProjectCanvasAvailability::Unavailable => labels::PUSHER_UNAVAILABLE,
    }
}

fn project_root_line(root: &ProjectCanvasAvailability) -> &'static str {
    match root {
        ProjectCanvasAvailability::Available => labels::PROJECT_ROOT_AVAILABLE,
        ProjectCanvasAvailability::Invalid => labels::PROJECT_ROOT_INVALID,
        ProjectCanvasAvailability::NotChosen => labels::PROJECT_ROOT_NOT_CHOSEN,
        ProjectCanvasAvailability::Unavailable => labels::PROJECT_ROOT_UNAVAILABLE,
    }
}

/// Repository hub: comparison base, uncommitted count and delivery pusher state.
pub(crate) fn repo_rows(repo: Option<&RepoFacts>) -> Div {
    let Some(repo) = repo else {
        return div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(labels::REPO_HUB)
                    .child(labels::REPO_UNAVAILABLE)
                    .child(labels::PROJECT_ROOT_UNAVAILABLE)
                    .child(labels::COMPARISON_BASE_READ_FAILED)
                    .child(labels::DIRTY_UNAVAILABLE),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(labels::DELIVERY_PORTS)
                    .child(labels::PUSHER_UNAVAILABLE),
            );
    };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(labels::REPO_HUB)
                .child(project_root_line(&repo.project_root))
                .child(repo.base.as_deref().map_or_else(
                    || labels::COMPARISON_BASE_UNAVAILABLE.to_owned(),
                    labels::comparison_base,
                ))
                .child(dirty_line(&repo.dirty))
                .child(comparison_line(&repo.user_copy)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(labels::DELIVERY_PORTS)
                .child(pusher_line(&repo.pushers)),
        )
}

/// Known keys: only this user's root public key, and only when this machine holds the root.
pub(crate) fn known_key_rows(root: Option<&RootStatus>, facts: &CertificationFacts) -> Div {
    let line = match root {
        None => labels::KNOWN_KEYS_UNAVAILABLE.to_owned(),
        Some(RootStatus::Rootless) => facts.user_key.as_ref().map_or_else(
            || labels::KEY_NOT_REPORTED.to_owned(),
            |key| labels::user_key(&labels::key_hex(key)),
        ),
        Some(
            RootStatus::Plaintext { public_key }
            | RootStatus::Locked { public_key }
            | RootStatus::Unlocked { public_key },
        ) => labels::user_key(&labels::key_hex(public_key)),
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labels::KNOWN_KEYS)
        .child(line)
}

fn delegation_line(phase: Option<DelegationPhase>) -> &'static str {
    match phase {
        Some(DelegationPhase::Prepared) => labels::DELEGATION_PREPARED,
        Some(DelegationPhase::StartAttempted) => labels::DELEGATION_START_ATTEMPTED,
        Some(DelegationPhase::Failed) => labels::DELEGATION_FAILED,
        Some(DelegationPhase::Running) => labels::DELEGATION_RUNNING,
        Some(DelegationPhase::Finished) => labels::DELEGATION_FINISHED,
        Some(DelegationPhase::Landed) => labels::DELEGATION_LANDED,
        None => labels::DELEGATION_UNKNOWN,
    }
}

/// Where one selected flow runs: its machine, that machine's certification, any remote run, and Move to.
pub(crate) fn stage_placement(
    status: Option<&MachineStatus>,
    facts: &CertificationFacts,
    detail: &TicketDetail,
    stage_number: u32,
    move_to: Option<AnyElement>,
    cx: &App,
) -> Div {
    let section = div()
        .flex()
        .flex_col()
        .gap_1()
        .pt_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(theme::ticket_heading(labels::STAGE_PLACEMENT.to_owned()));
    let Some(stage) = detail.stages.as_ref().and_then(|stages| {
        stages
            .iter()
            .find(|stage| stage.stage_number == stage_number)
    }) else {
        return section.child(labels::STAGES_UNAVAILABLE).children(move_to);
    };
    let local = status.map(|status| &status.inventory.local);
    let local_id = local
        .and_then(|local| local.machine_key.parse::<MachineIssuerId>().ok())
        .map(|id| id.to_string());
    let (runs_on, key) = match (&stage.placement_machine, local) {
        (None, Some(local)) => (labels::runs_on_here(&local.name), Some(local.machine_key.clone())),
        (Some(target), Some(local)) if local_id.as_deref() == Some(target.to_string().as_str()) => {
            (labels::runs_on_here(&local.name), Some(local.machine_key.clone()))
        }
        (None, None) => (labels::RUNS_ON_LOCAL_DEFAULT.to_owned(), None),
        (Some(target), _) => {
            let key = status.and_then(|status| {
                status
                    .peers
                    .admitted_remote_machines
                    .iter()
                    .find(|key| {
                        key.parse::<MachineIssuerId>()
                            .is_ok_and(|id| id.to_string() == target.to_string())
                    })
                    .cloned()
            });
            (labels::runs_on(&target.to_string()), key)
        }
    };
    section
        .child(runs_on)
        .child(key.map_or(labels::CERTIFICATION_UNAVAILABLE, |key| certification_line(facts, &key)))
        .children(
            stage
                .delegation_id
                .map(|_| delegation_line(stage.delegation_phase)),
        )
        .children(move_to.map(|actions| div().pt_2().flex().child(actions)))
}
