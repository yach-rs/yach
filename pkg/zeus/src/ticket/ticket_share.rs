use aves::coordination::messages::{ListShareGrantsInput, dispatch_list_share_grants};
use aves::coordination::{MemberStatus, ShareScope, UserId};
use gpui::{
    Context, Div, ElementId, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};

use crate::labels::project_view;
use crate::labels::publishing as publishing_labels;
use hades::project::{
    ProjectSharingState, ReadProjectSharingInput, SetShareGrantInput, dispatch_read_project_sharing,
    dispatch_set_share_grant,
};
use hades::publishing::OperationStatus;
use hades::ticket::{
    ChildSource, EntryStatus, FinishedStage, LaunchCurrentStageInput, SequenceDefinition, Ticket, TicketDetail,
    TicketError, TicketId, TicketState, dispatch_launch_current_stage,
};
use hades::user::{GetUserStateInput, dispatch_get_user_state};
use hermes::Scope;
use {
    crate::application::shell::services::DomainServices, crate::components::Button,
    crate::components::project_store::ProjectStore, crate::labels::project_view::ticket_share as labels,
};

pub(crate) enum Event {
    Close,
}

impl EventEmitter<Event> for View {}

#[derive(Clone)]
enum Sharing {
    Disabled,
    Enabling,
    Enabled {
        local_owner: bool,
        members: Vec<UserId>,
        grants: Option<Vec<UserId>>,
    },
}

#[derive(Default)]
struct State {
    sharing: Option<Sharing>,
    loading: bool,
    failed: bool,
    busy: bool,
    refresh_again: bool,
    pending_grant: Option<(UserId, bool)>,
    notice: Option<&'static str>,
}

pub(crate) struct View {
    detail: TicketDetail,
    domains: DomainServices,
    state: State,
    _watch: [Option<Subscription>; 2],
}

async fn read_sharing(project_id: String, ticket_id: TicketId, domains: DomainServices) -> Result<Sharing, ()> {
    let store = domains.store;
    let requests = domains.requests;
    let sharing = store
        .query(Scope::Project, &project_id, "", |requests| {
            let project_id = project_id.clone();
            async move { dispatch_read_project_sharing(&requests, ReadProjectSharingInput { project_id }).await }
        })
        .await
        .map_err(|_| ())?;
    match &sharing.state {
        ProjectSharingState::Disabled => Ok(Sharing::Disabled),
        ProjectSharingState::Enabling => Ok(Sharing::Enabling),
        ProjectSharingState::Enabled { domain, owner, members } => {
            let (domain, owner) = (*domain, *owner);
            let local_user = dispatch_get_user_state(&requests, GetUserStateInput {})
                .await
                .ok()
                .and_then(|output| output.state.public_id);
            let ticket_scope = uuid::Uuid::parse_str(&ticket_id.0)
                .ok()
                .map(|id| ShareScope::Ticket(*id.as_bytes()));
            let grants = if let Some(scope) = ticket_scope {
                store
                    .query(Scope::Ticket, &ticket_id.0, "", |requests| async move {
                        dispatch_list_share_grants(
                            &requests,
                            ListShareGrantsInput {
                                domain,
                                scope: Some(scope),
                                recipient: None,
                            },
                        )
                        .await
                    })
                    .await
                    .ok()
                    .map(|output| {
                        output
                            .records
                            .iter()
                            .filter(|grant| Some(grant.grantor) == local_user && grant.scope == scope && grant.active)
                            .map(|grant| grant.recipient)
                            .collect()
                    })
            } else {
                None
            };
            let local_owner = local_user.is_some_and(|user| {
                user == owner
                    || members
                        .iter()
                        .any(|member| member.member == user && member.status == MemberStatus::Active)
            });
            let mut recipients: Vec<_> = members
                .iter()
                .filter(|member| member.status == MemberStatus::Active && Some(member.member) != local_user)
                .map(|member| member.member)
                .collect();
            if Some(owner) != local_user && !recipients.contains(&owner) {
                recipients.push(owner);
            }
            Ok(Sharing::Enabled {
                local_owner,
                members: recipients,
                grants,
            })
        }
    }
}

impl View {
    pub(crate) fn new(detail: TicketDetail, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            detail,
            domains,
            state: State::default(),
            _watch: [None, None],
        };
        // Sharing belongs to the project and the grants to the ticket; the store announces a change to either.
        let ticket = &view.detail.view.ticket;
        view._watch = [
            ProjectStore::watch_project(&ticket.project_id.0, cx, |view: &mut Self, cx| view.refresh(cx)),
            ProjectStore::watch_ticket(&ticket.id, cx, |view: &mut Self, cx| view.refresh(cx)),
        ];
        view.refresh(cx);
        view
    }

    pub(crate) fn set_detail(&mut self, detail: TicketDetail, cx: &mut Context<Self>) {
        self.detail = detail;
        if publication_outcome(&self.detail).is_some() && self.state.notice == Some(labels::PUBLISH_PENDING) {
            self.state.notice = None;
        }
        self.refresh(cx);
    }

    pub(crate) fn close(&self, cx: &mut Context<Self>) {
        cx.emit(Event::Close);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.state.loading {
            self.state.refresh_again = true;
            return;
        }
        let project_id = self.detail.view.ticket.project_id.0.clone();
        let ticket_id = self.detail.view.ticket.id.clone();
        let domains = self.domains.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(read_sharing(project_id, ticket_id, domains));
        self.state.loading = true;
        self.state.failed = false;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.state.loading = false;
                match result {
                    Ok(Ok(sharing)) => {
                        view.state.sharing = Some(sharing);
                        view.state.failed = false;
                        view.settle_pending_grant();
                    }
                    _ => {
                        view.state.sharing = None;
                        view.state.failed = true;
                    }
                }
                if view.state.refresh_again {
                    view.state.refresh_again = false;
                    view.refresh(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_grant(&mut self, recipient: UserId, revoke: bool, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        let Ok(ticket_uuid) = uuid::Uuid::parse_str(&self.detail.view.ticket.id.0) else {
            self.state.failed = true;
            cx.notify();
            return;
        };
        let project_id = self.detail.view.ticket.project_id.0.clone();
        let requests = self.domains.requests.clone();
        let pending_recipient = recipient;
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_share_grant(
                &requests,
                SetShareGrantInput {
                    project_id,
                    recipient,
                    scope: ShareScope::Ticket(*ticket_uuid.as_bytes()),
                    revoke,
                },
            )
            .await
            .map(|output| (output.committed_height.is_some(), pending_recipient, revoke))
            .map_err(|_| labels::SAVE_FAILED)
        });
        self.state.busy = true;
        self.state.notice = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.state.busy = false;
                match result {
                    Ok(Ok((committed, recipient, revoke))) => {
                        if committed {
                            view.state.pending_grant = None;
                            view.state.notice = Some(labels::GRANT_COMMITTED);
                        } else {
                            view.state.pending_grant = Some((recipient, revoke));
                            view.state.notice = Some(labels::GRANT_PENDING);
                        }
                        // The grants just changed here, so the held ones are asked for again.
                        view.domains
                            .store
                            .invalidate(Scope::Ticket, &view.detail.view.ticket.id.0);
                        view.refresh(cx);
                    }
                    _ => {
                        view.state.notice = Some(labels::SAVE_FAILED);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn settle_pending_grant(&mut self) {
        let committed = match (&self.state.pending_grant, &self.state.sharing) {
            (
                Some((recipient, revoke)),
                Some(Sharing::Enabled {
                    grants: Some(grants), ..
                }),
            ) => grants.contains(recipient) == !*revoke,
            _ => false,
        };
        if committed {
            self.state.pending_grant = None;
            self.state.notice = Some(labels::GRANT_COMMITTED);
        }
    }

    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.busy || publication_reason(&self.detail.view.ticket).is_some() {
            return;
        }
        let requests = self.domains.requests.clone();
        let store = self.domains.store.clone();
        let ticket_id = self.detail.view.ticket.id.clone();
        let approval_ticket = ticket_id.clone();
        let approval_project = self.detail.view.ticket.project_id.clone();
        let approval_domains = self.domains.clone();
        let project_id = self.detail.view.ticket.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            // Fresh reads: publishing must not rest on a held ticket or a held sharing state.
            let detail = store
                .fresh_ticket_detail(&ticket_id)
                .await
                .map_err(|_| labels::PUBLISH_FAILED)?;
            let sharing = dispatch_read_project_sharing(&requests, ReadProjectSharingInput { project_id })
                .await
                .map_err(|_| labels::PUBLISH_FAILED)?
                .state;
            if !matches!(sharing, ProjectSharingState::Enabled { .. }) {
                return Err(labels::PUBLISH_SHARING_REQUIRED);
            }
            if let Some(reason) = publication_reason(&detail.view.ticket) {
                return Err(reason);
            }
            match dispatch_launch_current_stage(&requests, LaunchCurrentStageInput { ticket_id }).await {
                Ok(_) => Ok(false),
                Err(TicketError::SetupNotApproved) => Ok(true),
                Err(_) => Err(labels::PUBLISH_FAILED),
            }
        });
        self.state.busy = true;
        self.state.notice = None;
        cx.notify();
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |view, window, cx| {
                view.state.busy = false;
                view.state.notice = match result {
                    Ok(Ok(true)) => {
                        crate::project::workspace_setup::open(
                            window,
                            cx,
                            approval_domains,
                            approval_project,
                            Some(approval_ticket),
                        );
                        None
                    }
                    Ok(Ok(false)) => Some(labels::PUBLISH_PENDING),
                    Ok(Err(reason)) => Some(reason),
                    Err(_) => Some(labels::PUBLISH_FAILED),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn member_rows(&self, owner: bool, members: &[UserId], grants: Option<&[UserId]>, cx: &mut Context<Self>) -> Div {
        let mut rows = div().flex().flex_col().gap_2().child(labels::MEMBERS);
        if grants.is_none() {
            rows = rows.child(labels::GRANTS_NOT_CHECKED);
        }
        if !owner {
            rows = rows.child(labels::OWNER_ONLY);
        }
        if members.is_empty() {
            return rows.child(labels::NO_MEMBERS);
        }
        for recipient in members {
            let member = *recipient;
            let key = project_view::key_hex(&member.0);
            let granted = grants.is_some_and(|grants| grants.contains(&member));
            let button = Button::new(ElementId::Name(["ticket-share-grant-", &key].concat().into()))
                .label(if granted { labels::REVOKE } else { labels::GRANT })
                .disabled(!owner || self.state.busy || grants.is_none())
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_grant(member, granted, cx)));
            rows = rows.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(key)
                    .child(button)
                    .child(labels::COPIES_WARNING),
            );
        }
        rows
    }
}

fn publication_reason(ticket: &Ticket) -> Option<&'static str> {
    if ticket.state != TicketState::Active {
        return Some(labels::NOT_ACTIVE);
    }
    let Some(index) = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage)
    else {
        return Some(labels::CURRENT_UNAVAILABLE);
    };
    let current = &ticket.entries[index];
    if current.status != EntryStatus::Upcoming {
        return Some(labels::NOT_UPCOMING);
    }
    if !matches!(
        &current.definition,
        SequenceDefinition::Publication {
            child: ChildSource::Pinned { .. },
            ..
        }
    ) {
        return Some(labels::NO_PUBLICATION);
    }
    if index == 0 {
        return Some(labels::PRIOR_WORK_MISSING);
    }
    let landed = ticket.entries[..index].iter().all(|entry| {
        matches!(
            entry.status,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
            }
        ) && entry.landed_commit().is_some()
    });
    (!landed).then_some(labels::PRIOR_WORK_NOT_LANDED)
}

fn publication_outcome(detail: &TicketDetail) -> Option<&'static str> {
    let stage = detail
        .stages
        .as_ref()?
        .iter()
        .find(|stage| stage.stage_number == detail.view.ticket.current_stage)?;
    let receipts = &stage.receipts.operations;
    if receipts
        .iter()
        .any(|receipt| receipt.status == OperationStatus::Uncertain)
    {
        Some(publishing_labels::OPERATION_UNCERTAIN)
    } else if receipts
        .iter()
        .any(|receipt| receipt.status == OperationStatus::Running)
    {
        Some(labels::OUTCOME_PENDING)
    } else if receipts
        .iter()
        .any(|receipt| receipt.status == OperationStatus::Cancelled)
    {
        Some(publishing_labels::OPERATION_CANCELLED)
    } else if receipts
        .iter()
        .any(|receipt| receipt.status == OperationStatus::Failed)
    {
        Some(labels::PUBLISH_FAILED)
    } else if receipts
        .iter()
        .any(|receipt| receipt.status == OperationStatus::Succeeded)
    {
        Some(labels::PUBLISH_COMPLETED)
    } else {
        None
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .id("ticket-share-panel")
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(labels::TITLE)
                    .child(div().flex_1())
                    .child(
                        Button::new("ticket-share-close")
                            .label(labels::CLOSE)
                            .ghost()
                            .on_click(cx.listener(|view, _, _, cx| view.close(cx))),
                    ),
            );
        if self.state.loading {
            body = body.child(labels::LOADING);
        } else if self.state.failed {
            body = body.child(labels::FAILED).child(
                Button::new("ticket-share-retry")
                    .label(labels::RETRY)
                    .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
            );
        } else {
            match self.state.sharing.clone() {
                Some(Sharing::Disabled) => {
                    body = body.child(labels::DISABLED);
                }
                Some(Sharing::Enabling) => body = body.child(labels::ENABLING),
                Some(Sharing::Enabled {
                    local_owner,
                    members,
                    grants,
                }) => {
                    body = body.child(self.member_rows(local_owner, &members, grants.as_deref(), cx));
                }
                None => body = body.child(labels::FAILED),
            }
        }
        if let Some(reason) = publication_reason(&self.detail.view.ticket) {
            body = body
                .child(
                    Button::new("ticket-share-publish")
                        .label(labels::PUBLISH)
                        .disabled(true),
                )
                .child(reason);
        } else if matches!(self.state.sharing, Some(Sharing::Enabled { .. })) {
            body = body.child(
                Button::new("ticket-share-publish")
                    .label(labels::PUBLISH)
                    .disabled(self.state.busy)
                    .primary()
                    .on_click(cx.listener(|view, _, window, cx| view.publish(window, cx))),
            );
        } else {
            body = body
                .child(
                    Button::new("ticket-share-publish")
                        .label(labels::PUBLISH)
                        .disabled(true),
                )
                .child(labels::PUBLISH_SHARING_REQUIRED);
        }
        if let Some(outcome) = publication_outcome(&self.detail) {
            body = body.child(outcome);
        }
        if let Some(stage) = self.detail.stages.as_ref().and_then(|stages| {
            stages
                .iter()
                .find(|stage| stage.stage_number == self.detail.view.ticket.current_stage)
        }) {
            for item in stage
                .receipts
                .operations
                .iter()
                .flat_map(|receipt| &receipt.items)
            {
                if let Some(summary) = item.summary {
                    body = body.child(publishing_labels::item_summary(summary));
                }
            }
        }
        if let Some(notice) = self.state.notice {
            body = body.child(notice);
        }
        body
    }
}
