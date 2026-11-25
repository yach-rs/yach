use aves::auth::MachineIssuerId;
use aves::coordination::messages::{
    GetEffectiveRosterInput, GetMemberAuthorityInput, GetMemberPowerInput, ListShareGrantsInput,
    dispatch_get_effective_roster, dispatch_get_member_authority, dispatch_get_member_power,
    dispatch_list_share_grants,
};
use aves::coordination::{
    AUTHORITY_RULES_VERSION, DomainId, InvitationRecord, MachineId, MemberRecord, MemberStatus, ShareGrantChanged,
    ShareScope, UserId,
};
use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div,
};
use gpui_kit::component::Disableable as _;

use crate::application::shell::services::DomainServices;
use crate::components::layout;
use hades::project::{
    DecideSharingMemberInput, EnableProjectSharingInput, InviteSharingMemberInput, ListSharingAcceptancesInput,
    MemberMachineCertificationState, MemberParticipationStatus, ProjectMyCollectiveParticipation, ProjectSharingState,
    ReadMyCollectiveParticipationInput, ReadProjectSharingInput, RegisterMemberMachineInput, RemoveSharingMemberInput,
    SetChainPolicyInput, SetMemberPowerInput, SetMyValidatorSplitInput, SetShareGrantInput,
    dispatch_decide_sharing_member, dispatch_enable_project_sharing, dispatch_invite_sharing_member,
    dispatch_list_sharing_acceptances, dispatch_read_my_collective_participation, dispatch_read_project_sharing,
    dispatch_register_member_machine, dispatch_remove_sharing_member, dispatch_set_chain_policy,
    dispatch_set_member_power, dispatch_set_my_validator_split, dispatch_set_share_grant,
};
use hades::ticket::{ProjectId, TicketId};
use hades::user::{GetUserStateInput, dispatch_get_user_state};
use hermes::Scope;
use {
    crate::components::Button, crate::components::Input, crate::components::InputState, crate::labels::project_view,
    crate::labels::project_view::terrain_sharing as labels,
};

#[derive(Default)]
struct State {
    sharing: Option<ProjectSharingState>,
    acceptances: Option<Vec<InvitationRecord>>,
    grants: Option<Vec<ShareGrantChanged>>,
    powers: Option<Vec<(UserId, u64)>>,
    tickets: Option<Vec<(TicketId, String)>>,
    participation: Option<ProjectMyCollectiveParticipation>,
    loading: bool,
    failed: bool,
    generation: u64,
    busy: bool,
    error: Option<&'static str>,
    user: Option<UserId>,
    certified_machines: Option<Vec<MachineId>>,
    member_badges: Option<Vec<(String, bool)>>,
    validators: Option<Vec<UserId>>,
    halted: Option<bool>,
    certification: Option<MemberMachineCertificationState>,
}

#[derive(Clone)]
struct LoadedState {
    sharing: ProjectSharingState,
    acceptances: Option<Vec<InvitationRecord>>,
    participation: Option<ProjectMyCollectiveParticipation>,
    collective: Option<CollectiveDetails>,
    tickets: Option<Vec<(TicketId, String)>>,
    user: Option<UserId>,
}

#[derive(Clone)]
struct CollectiveDetails {
    grants: Option<Vec<ShareGrantChanged>>,
    powers: Option<Vec<(UserId, u64)>>,
    certified_machines: Option<Vec<MachineId>>,
    member_badges: Option<Vec<(String, bool)>>,
    validators: Option<Vec<UserId>>,
    halted: Option<bool>,
}

async fn read_collective_details(
    domains: DomainServices,
    domain: DomainId,
    members: &[MemberRecord],
    user: Option<UserId>,
) -> CollectiveDetails {
    let requests = domains.requests;
    let grants = dispatch_list_share_grants(
        &requests,
        ListShareGrantsInput {
            domain,
            scope: None,
            recipient: None,
        },
    )
    .await
    .ok()
    .map(|result| result.records);
    let roster = dispatch_get_effective_roster(&requests, GetEffectiveRosterInput { domain, height: None })
        .await
        .ok();
    let halted = roster.as_ref().map(|result| result.halted.is_some());
    let validators = roster.as_ref().map(|result| {
        result
            .validators
            .iter()
            .map(|validator| validator.member)
            .collect()
    });
    let validator_machines = roster.map(|validators| {
        validators
            .validators
            .into_iter()
            .filter_map(|validator| {
                validator
                    .machine_key
                    .to_string()
                    .parse::<MachineIssuerId>()
                    .ok()
            })
            .collect::<Vec<_>>()
    });
    let mut powers = Vec::with_capacity(members.len());
    let mut certified_machines = None;
    let mut member_badges = Vec::new();
    for member in members
        .iter()
        .filter(|member| member.status == MemberStatus::Active)
    {
        let total = dispatch_get_member_power(
            &requests,
            GetMemberPowerInput {
                domain,
                member: member.member,
            },
        )
        .await
        .ok()
        .and_then(|result| result.power)
        .map(|power| power.total);
        if let Some(total) = total {
            powers.push((member.member, total));
        }
        if let Some(authority) = dispatch_get_member_authority(
            &requests,
            GetMemberAuthorityInput {
                domain,
                member: member.member,
            },
        )
        .await
        .ok()
        .and_then(|result| result.authority)
        {
            let machines = authority
                .certified_machines
                .into_iter()
                .map(|certificate| {
                    let issuer = certificate
                        .machine_key
                        .to_string()
                        .parse::<MachineIssuerId>()
                        .ok();
                    (certificate.machine, issuer.map(|issuer| issuer.to_string()))
                })
                .collect::<Vec<_>>();
            if Some(member.member) == user {
                certified_machines = Some(machines.iter().map(|(machine, _)| *machine).collect());
            }
            if let Some(validator_machines) = &validator_machines {
                member_badges.extend(machines.into_iter().filter_map(|(_, machine)| {
                    machine.map(|machine| {
                        let issuer = machine.parse::<MachineIssuerId>().ok();
                        (
                            machine,
                            issuer.is_some_and(|issuer| validator_machines.contains(&issuer)),
                        )
                    })
                }));
            }
        }
    }
    if certified_machines.is_none()
        && let Some(member) = user
    {
        certified_machines = dispatch_get_member_authority(&requests, GetMemberAuthorityInput { domain, member })
            .await
            .ok()
            .and_then(|result| result.authority)
            .map(|authority| {
                authority
                    .certified_machines
                    .into_iter()
                    .map(|certificate| certificate.machine)
                    .collect()
            });
    }
    CollectiveDetails {
        grants,
        powers: Some(powers),
        certified_machines,
        member_badges: validator_machines.map(|_| member_badges),
        validators,
        halted,
    }
}

async fn read_state(
    project_id: String,
    domains: DomainServices,
) -> Result<LoadedState, hades::utils::error::YachError> {
    let requests = domains.requests.clone();
    let sharing = dispatch_read_project_sharing(
        &requests,
        ReadProjectSharingInput {
            project_id: project_id.clone(),
        },
    )
    .await?;
    let user = dispatch_get_user_state(&requests, GetUserStateInput {})
        .await
        .ok()
        .and_then(|result| result.state.public_id);
    let acceptances = dispatch_list_sharing_acceptances(
        &requests,
        ListSharingAcceptancesInput {
            project_id: project_id.clone(),
        },
    )
    .await
    .ok()
    .map(|result| result.acceptances);
    let participation = dispatch_read_my_collective_participation(
        &requests,
        ReadMyCollectiveParticipationInput {
            project_id: project_id.clone(),
        },
    )
    .await
    .ok()
    .map(|result| result.state);
    let tickets = domains
        .store
        .project_tickets(&project_id)
        .and_then(Result::ok)
        .map(|tickets| {
            tickets
                .into_iter()
                .map(|ticket| (ticket.view.ticket.id, ticket.view.ticket.title))
                .collect()
        });
    let collective = match &sharing.state {
        ProjectSharingState::Enabled { domain, members, .. } => {
            Some(read_collective_details(domains, *domain, members, user).await)
        }
        ProjectSharingState::Disabled | ProjectSharingState::Enabling => None,
    };
    Ok(LoadedState {
        sharing: sharing.state,
        acceptances,
        participation,
        collective,
        tickets,
        user,
    })
}

pub(crate) struct View {
    project_id: ProjectId,
    domains: DomainServices,
    state: State,
    invitee: Entity<InputState>,
    power: Entity<InputState>,
    split: Entity<InputState>,
}

impl View {
    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let invitee = cx.new(|cx| InputState::new(window, cx));
        let power = cx.new(|cx| InputState::new(window, cx));
        let split = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SPLIT_HINT));
        Self {
            project_id,
            domains,
            state: State::default(),
            invitee,
            power,
            split,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.state.loading {
            return;
        }
        self.state.generation = self.state.generation.wrapping_add(1);
        let generation = self.state.generation;
        let project_id = self.project_id.0.clone();
        let domains = self.domains.clone();
        // The whole sharing state is one answer held by the store until the project changes.
        let task = self.domains.runtime.spawn(async move {
            let store = domains.store.clone();
            store
                .query(Scope::Project, &project_id, "", |_| {
                    read_state(project_id.clone(), domains)
                })
                .await
        });
        self.state.loading = true;
        self.state.failed = false;
        self.state.error = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.state.generation != generation {
                    return;
                }
                view.state.loading = false;
                match result {
                    Ok(Ok(loaded)) => {
                        let loaded = (*loaded).clone();
                        let LoadedState {
                            sharing,
                            acceptances,
                            participation,
                            collective,
                            tickets,
                            user,
                        } = loaded;
                        view.state.halted = collective.as_ref().and_then(|details| details.halted);
                        view.state.sharing = Some(sharing);
                        view.state.acceptances = acceptances;
                        view.state.participation = participation;
                        if let Some(collective) = collective {
                            view.state.grants = collective.grants;
                            view.state.powers = collective.powers;
                            view.state.certified_machines = collective.certified_machines;
                            view.state.member_badges = collective.member_badges;
                            view.state.validators = collective.validators;
                        } else {
                            view.state.grants = None;
                            view.state.powers = None;
                            view.state.certified_machines = None;
                            view.state.member_badges = None;
                            view.state.validators = None;
                            view.state.halted = None;
                        }
                        view.state.tickets = tickets;
                        view.state.user = user;
                        view.state.failed = false;
                    }
                    Ok(Err(_)) | Err(_) => {
                        view.state.sharing = None;
                        view.state.acceptances = None;
                        view.state.participation = None;
                        view.state.grants = None;
                        view.state.powers = None;
                        view.state.certified_machines = None;
                        view.state.member_badges = None;
                        view.state.validators = None;
                        view.state.halted = None;
                        view.state.tickets = None;
                        view.state.user = None;
                        view.state.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn member_machine_badges(&self) -> Vec<(String, bool)> {
        self.state.member_badges.clone().unwrap_or_default()
    }

    fn split_machines(&self) -> Vec<MachineId> {
        let mut machines = self
            .state
            .participation
            .as_ref()
            .map_or_else(Vec::new, |participation| {
                participation
                    .my_split
                    .iter()
                    .map(|(machine, _)| *machine)
                    .collect()
            });
        if let Some(certified_machines) = &self.state.certified_machines {
            for machine in certified_machines {
                if !machines.contains(machine) {
                    machines.push(*machine);
                }
            }
        }
        machines
    }

    fn owner(&self) -> bool {
        match &self.state.sharing {
            Some(ProjectSharingState::Enabled { owner, .. }) => self.state.user == Some(*owner),
            Some(ProjectSharingState::Disabled | ProjectSharingState::Enabling) => self.state.user.is_some(),
            None => false,
        }
    }

    fn can_grant(&self) -> bool {
        match (&self.state.sharing, self.state.user) {
            (Some(ProjectSharingState::Enabled { owner, members, .. }), Some(user)) => {
                user == *owner
                    || members
                        .iter()
                        .any(|member| member.member == user && member.status == MemberStatus::Active)
            }
            _ => false,
        }
    }

    fn finish<E: Send + 'static>(&mut self, task: tokio::task::JoinHandle<Result<(), E>>, cx: &mut Context<Self>) {
        self.state.busy = true;
        self.state.error = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.state.busy = false;
                if matches!(result, Ok(Ok(()))) {
                    // Sharing just changed here, so the held state is asked for again.
                    view.domains
                        .store
                        .invalidate(Scope::Project, &view.project_id.0);
                    view.refresh(cx);
                } else {
                    view.state.error = Some(labels::WRITE_FAILED);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn enable(&mut self, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_enable_project_sharing(&requests, EnableProjectSharingInput { project_id })
                .await
                .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn invite(&mut self, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let Ok(expected_peer) = self.invitee.read(cx).value().to_string().parse() else {
            self.state.error = Some(labels::INVALID_MACHINE);
            cx.notify();
            return;
        };
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_invite_sharing_member(
                &requests,
                InviteSharingMemberInput {
                    project_id,
                    expected_peer,
                },
            )
            .await
            .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn decide(&mut self, invitation: InvitationRecord, approve: bool, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let project_id = self.project_id.0.clone();
        let invitation_id = invitation.invitation.invitation;
        let target_user = invitation.invitation.target_user;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_decide_sharing_member(
                &requests,
                DecideSharingMemberInput {
                    project_id,
                    invitation_id,
                    target_user,
                    approve,
                },
            )
            .await
            .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn remove(&mut self, member: UserId, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_remove_sharing_member(&requests, RemoveSharingMemberInput { project_id, member })
                .await
                .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn set_power(&mut self, member: UserId, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let Ok(total) = self.power.read(cx).value().to_string().parse::<u64>() else {
            self.state.error = Some(labels::INVALID_POWER);
            cx.notify();
            return;
        };
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_member_power(
                &requests,
                SetMemberPowerInput {
                    project_id,
                    member,
                    total,
                },
            )
            .await
            .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn set_policy(&mut self, cx: &mut Context<Self>) {
        if self.state.busy || !self.owner() {
            return;
        }
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_chain_policy(
                &requests,
                SetChainPolicyInput {
                    project_id,
                    rules_version: AUTHORITY_RULES_VERSION,
                },
            )
            .await
            .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn register_machine(&mut self, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_register_member_machine(&requests, RegisterMemberMachineInput { project_id }).await
        });
        self.state.busy = true;
        self.state.error = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.state.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        view.state.certification = Some(output.certification);
                        view.domains
                            .store
                            .invalidate(Scope::Project, &view.project_id.0);
                        view.refresh(cx);
                    }
                    _ => {
                        view.state.error = Some(labels::WRITE_FAILED);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn save_split(&mut self, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        if self.state.participation.is_none() {
            return;
        }
        if self.state.certified_machines.is_none() {
            self.state.error = Some(labels::MACHINES_NOT_CHECKED);
            cx.notify();
            return;
        }
        let machine_ids = self.split_machines();
        let split_text = self.split.read(cx).value().to_string();
        let weights = split_text
            .split(',')
            .map(str::trim)
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>();
        let Ok(weights) = weights else {
            self.state.error = Some(labels::INVALID_SPLIT);
            cx.notify();
            return;
        };
        if machine_ids.is_empty() || weights.len() != machine_ids.len() || weights.contains(&0) {
            self.state.error = Some(labels::INVALID_SPLIT);
            cx.notify();
            return;
        }
        let parts = machine_ids.into_iter().zip(weights).collect::<Vec<_>>();
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_my_validator_split(&requests, SetMyValidatorSplitInput { project_id, parts })
                .await
                .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn set_grant(&mut self, member: UserId, scope: ShareScope, revoke: bool, cx: &mut Context<Self>) {
        if self.state.busy || !self.can_grant() {
            return;
        }
        let project_id = self.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_share_grant(
                &requests,
                SetShareGrantInput {
                    project_id,
                    recipient: member,
                    scope,
                    revoke,
                },
            )
            .await
            .map(|_| ())
        });
        self.finish(task, cx);
    }

    fn member_row(
        &mut self,
        member: &MemberRecord,
        owner: bool,
        project_scope: Option<ShareScope>,
        cx: &mut Context<Self>,
    ) -> Div {
        let member_id = member.member;
        let identity = project_view::key_hex(&member_id.0);
        let is_validator = self
            .state
            .validators
            .as_ref()
            .map(|validators| validators.contains(&member_id));
        let grants_loaded = self.state.grants.is_some();
        let project_granted = project_scope.is_some_and(|scope| {
            self.state.grants.as_ref().is_some_and(|grants| {
                grants.iter().any(|grant| {
                    Some(grant.grantor) == self.state.user
                        && grant.recipient == member_id
                        && grant.scope == scope
                        && grant.active
                })
            })
        });
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(identity.clone())
            .child(match is_validator {
                Some(true) => labels::VALIDATOR,
                Some(false) => labels::SHARING_ONLY,
                None => labels::NOT_CHECKED,
            })
            .child(labels::POWER)
            .child(
                self.state
                    .powers
                    .as_ref()
                    .and_then(|powers| powers.iter().find(|(id, _)| *id == member_id))
                    .map_or_else(|| labels::NOT_CHECKED.to_owned(), |(_, total)| total.to_string()),
            )
            .child(
                Button::new(ElementId::Name(["terrain-sharing-power-", &identity].concat().into()))
                    .label(labels::SAVE_POWER)
                    .disabled(!owner || self.state.busy)
                    .on_click(cx.listener(move |view, _, _, cx| view.set_power(member_id, cx))),
            )
            .child(
                Button::new(ElementId::Name(
                    ["terrain-sharing-project-grant-", &identity]
                        .concat()
                        .into(),
                ))
                .label(if !grants_loaded {
                    labels::NOT_CHECKED
                } else if project_granted {
                    labels::REVOKE
                } else {
                    labels::PROJECT_GRANT
                })
                .disabled(!self.can_grant() || self.state.busy || project_scope.is_none() || !grants_loaded)
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(scope) = project_scope {
                        view.set_grant(member_id, scope, project_granted, cx);
                    }
                })),
            )
            .child(labels::COPIES_WARNING)
            .child(
                Button::new(ElementId::Name(["terrain-sharing-remove-", &identity].concat().into()))
                    .label(labels::REMOVE)
                    .disabled(!owner || self.state.busy)
                    .on_click(cx.listener(move |view, _, _, cx| view.remove(member_id, cx))),
            );
        row.children(self.ticket_grant_rows(member_id, &identity, self.can_grant(), cx))
    }

    fn ticket_grant_rows(&self, member: UserId, identity: &str, owner: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let grants_loaded = self.state.grants.is_some();
        let mut rows = Vec::new();
        if let Some(tickets) = &self.state.tickets {
            for (ticket_id, title) in tickets {
                let Ok(ticket_uuid) = uuid::Uuid::parse_str(&ticket_id.0) else {
                    continue;
                };
                let scope = ShareScope::Ticket(*ticket_uuid.as_bytes());
                let granted = self.state.grants.as_ref().is_some_and(|grants| {
                    grants.iter().any(|grant| {
                        Some(grant.grantor) == self.state.user
                            && grant.recipient == member
                            && grant.scope == scope
                            && grant.active
                    })
                });
                let id = ElementId::Name(
                    ["terrain-sharing-ticket-grant-", identity, "-", &ticket_id.0]
                        .concat()
                        .into(),
                );
                rows.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(title.clone())
                        .child(
                            Button::new(id)
                                .label(if !grants_loaded {
                                    labels::NOT_CHECKED
                                } else if granted {
                                    labels::REVOKE
                                } else {
                                    labels::TICKET_GRANT
                                })
                                .disabled(!owner || self.state.busy || !grants_loaded)
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.set_grant(member, scope, granted, cx)),
                                ),
                        )
                        .child(labels::COPIES_WARNING),
                );
            }
        }
        rows
    }

    fn member_rows(
        &mut self,
        members: &[MemberRecord],
        owner: bool,
        project_scope: Option<ShareScope>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut rows = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::MEMBERS)
            .child(labels::POWER_INSTRUCTIONS)
            .child(Input::new(&self.power).disabled(!owner || self.state.busy));
        if self.state.tickets.is_none() {
            rows = rows.child(labels::TICKETS_NOT_CHECKED);
        }
        if self.state.grants.is_none() {
            rows = rows.child(labels::GRANTS_NOT_CHECKED);
        }
        let mut active_count = 0;
        for member in members
            .iter()
            .filter(|member| member.status == MemberStatus::Active)
        {
            active_count += 1;
            rows = rows.child(self.member_row(member, owner, project_scope, cx));
        }
        if let Some(ProjectSharingState::Enabled {
            owner: collective_owner,
            ..
        }) = &self.state.sharing
        {
            let collective_owner = *collective_owner;
            if Some(collective_owner) != self.state.user
                && !members
                    .iter()
                    .any(|member| member.member == collective_owner && member.status == MemberStatus::Active)
            {
                active_count += 1;
                let identity = project_view::key_hex(&collective_owner.0);
                let grants_loaded = self.state.grants.is_some();
                let granted = project_scope.is_some_and(|scope| {
                    self.state.grants.as_ref().is_some_and(|grants| {
                        grants.iter().any(|grant| {
                            Some(grant.grantor) == self.state.user
                                && grant.recipient == collective_owner
                                && grant.scope == scope
                                && grant.active
                        })
                    })
                });
                let row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(identity.clone())
                    .child(
                        Button::new(ElementId::Name(
                            ["terrain-sharing-project-grant-", &identity]
                                .concat()
                                .into(),
                        ))
                        .label(if !grants_loaded {
                            labels::NOT_CHECKED
                        } else if granted {
                            labels::REVOKE
                        } else {
                            labels::PROJECT_GRANT
                        })
                        .disabled(!self.can_grant() || self.state.busy || project_scope.is_none() || !grants_loaded)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(scope) = project_scope {
                                view.set_grant(collective_owner, scope, granted, cx);
                            }
                        })),
                    )
                    .child(labels::COPIES_WARNING)
                    .children(self.ticket_grant_rows(collective_owner, &identity, self.can_grant(), cx));
                rows = rows.child(row);
            }
        }
        if active_count == 0 {
            rows = rows.child(labels::NO_MEMBERS);
        }
        rows
    }

    fn owner_controls(&self, owner: bool, cx: &Context<Self>) -> Div {
        let locked = !owner;
        let mut controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::INVITE_MACHINE)
            .child(Input::new(&self.invitee).disabled(locked || self.state.busy))
            .child(
                Button::new("terrain-sharing-invite")
                    .label(labels::INVITE)
                    .disabled(locked || self.state.busy)
                    .on_click(cx.listener(|view, _, _, cx| view.invite(cx))),
            )
            .child(labels::RULES_VERSION)
            .child(
                Button::new("terrain-sharing-policy")
                    .label(labels::SET_POLICY)
                    .disabled(locked || self.state.busy)
                    .on_click(cx.listener(|view, _, _, cx| view.set_policy(cx))),
            );
        if locked {
            controls = controls.child(labels::OWNER_LOCKED);
        }
        controls
    }

    fn acceptance_rows(&self, owner: bool, cx: &Context<Self>) -> Div {
        let mut rows = div().flex().flex_col().gap_2().child(labels::ACCEPTANCES);
        let Some(acceptances) = &self.state.acceptances else {
            return rows.child(labels::NOT_CHECKED);
        };
        let mut pending = 0;
        for acceptance in acceptances
            .iter()
            .filter(|record| record.decision.is_none())
        {
            pending += 1;
            let decision = acceptance.clone();
            let denial = acceptance.clone();
            let invitation_id = project_view::key_hex(&acceptance.invitation.invitation.0);
            rows = rows.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(project_view::key_hex(&acceptance.invitation.target_user.0))
                    .child(
                        Button::new(ElementId::Name(
                            ["terrain-sharing-approve-", &invitation_id].concat().into(),
                        ))
                        .label(labels::APPROVE)
                        .disabled(!owner || self.state.busy)
                        .on_click(cx.listener(move |view, _, _, cx| view.decide(decision.clone(), true, cx))),
                    )
                    .child(
                        Button::new(ElementId::Name(
                            ["terrain-sharing-deny-", &invitation_id].concat().into(),
                        ))
                        .label(labels::DENY)
                        .disabled(!owner || self.state.busy)
                        .on_click(cx.listener(move |view, _, _, cx| view.decide(denial.clone(), false, cx))),
                    ),
            );
        }
        if pending == 0 {
            rows = rows.child(labels::NO_ACCEPTANCES);
        }
        rows
    }

    fn participation_body(&self, participation: &ProjectMyCollectiveParticipation, cx: &Context<Self>) -> Div {
        let certification = self
            .state
            .certification
            .map_or(labels::NOT_CHECKED, |state| match state {
                MemberMachineCertificationState::Committed => labels::CERTIFICATE_COMMITTED,
                MemberMachineCertificationState::Pending => labels::CERTIFICATE_PENDING,
                MemberMachineCertificationState::Rejected => labels::CERTIFICATE_REJECTED,
            });
        let status = match participation.status {
            MemberParticipationStatus::Committed => labels::SPLIT_COMMITTED,
            MemberParticipationStatus::Pending => labels::SPLIT_PENDING,
            MemberParticipationStatus::Rejected => labels::SPLIT_REJECTED,
        };
        let split_machines = self.split_machines();
        let machine_notice = match (&self.state.certified_machines, split_machines.is_empty()) {
            (None, _) => labels::MACHINES_NOT_CHECKED,
            (Some(_), true) => labels::NO_CERTIFIED_MACHINES,
            (Some(_), false) => labels::SPLIT_HINT,
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(status)
            .child(certification)
            .child(labels::MY_SPLIT)
            .children(split_machines.iter().map(|machine| {
                let parts = participation
                    .my_split
                    .iter()
                    .find(|(split_machine, _)| split_machine == machine)
                    .map_or_else(|| labels::NOT_CHECKED.to_owned(), |(_, parts)| parts.to_string());
                div().child(project_view::key_hex(&machine.0)).child(parts)
            }));
        body = body
            .child(machine_notice)
            .child(
                Input::new(&self.split)
                    .disabled(self.state.busy || self.state.certified_machines.is_none() || split_machines.is_empty()),
            )
            .child(
                Button::new("terrain-sharing-register-machine")
                    .label(labels::REGISTER_MACHINE)
                    .disabled(
                        self.state.busy || self.state.certification == Some(MemberMachineCertificationState::Committed),
                    )
                    .on_click(cx.listener(|view, _, _, cx| view.register_machine(cx))),
            )
            .child(
                Button::new("terrain-sharing-save-split")
                    .label(labels::SAVE_SPLIT)
                    .disabled(self.state.busy || self.state.certified_machines.is_none() || split_machines.is_empty())
                    .on_click(cx.listener(|view, _, _, cx| view.save_split(cx))),
            );
        body
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = self.owner();
        let project_scope = uuid::Uuid::parse_str(&self.project_id.0)
            .ok()
            .map(|id| ShareScope::Project(*id.as_bytes()));
        let mut body = div()
            .id("terrain-project-sharing")
            .flex()
            .flex_col()
            .gap_3()
            .child(layout::section_header(labels::TITLE, cx));
        if self.state.loading {
            body = body.child(layout::loading_line(labels::LOADING, cx));
        } else if self.state.failed {
            body = body.child(labels::FAILED);
        } else {
            match self.state.sharing.clone() {
                Some(ProjectSharingState::Disabled) => {
                    body = body.child(labels::DISABLED).child(
                        div().flex().child(
                            Button::new("terrain-sharing-enable")
                                .label(labels::ENABLE)
                                .outline()
                                .disabled(!owner || self.state.busy)
                                .on_click(cx.listener(|view, _, _, cx| view.enable(cx))),
                        ),
                    );
                    if !owner {
                        body = body.child(labels::ENABLE_LOCKED);
                    }
                }
                Some(ProjectSharingState::Enabling) => body = body.child(labels::ENABLING),
                Some(ProjectSharingState::Enabled { members, .. }) => {
                    body = body.child(self.member_rows(&members, owner, project_scope, cx));
                    body = body.child(self.owner_controls(owner, cx));
                    body = body.child(self.acceptance_rows(owner, cx));
                    if self.state.participation.is_none()
                        && members.iter().any(|member| {
                            Some(member.member) == self.state.user && member.status == MemberStatus::Active
                        })
                    {
                        body = body.child(labels::PARTICIPATION_NOT_CHECKED);
                    }
                }
                None => body = body.child(labels::FAILED),
            }
            let local_halted = self
                .state
                .participation
                .as_ref()
                .is_some_and(|participation| participation.halted.is_some());
            if let Some(participation) = self.state.participation.clone() {
                body = body.child(self.participation_body(&participation, cx));
            }
            if self.state.halted == Some(true) || local_halted {
                body = body.child(labels::HALTED);
            }
        }
        if let Some(error) = self.state.error {
            body = body.child(error);
        }
        body
    }
}
