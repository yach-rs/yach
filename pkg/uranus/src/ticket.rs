//! The Ticket screen: the stage line and, for the selected stage, its actions, tasks,
//! reviews, workbook documents and where it runs.

use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use hades::documents::TicketBundleRetrievedOutput;
use hades::gate::{DecisionKind, VoteDecision};
use hades::ticket::{EntryStatus, SequenceDefinition, TicketDetail, TicketId, TicketState};
use hermes::{Call, PipeClient, Scope, Store, TicketAction};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::chat::Detail;
use crate::chat_pages::page_detail;
use crate::common::{
    Eligibility, HostReason, HostStatus, Nested, cached, eligibility_reason, load_status, read_status, reason_value,
    stage_line, status_reason, wire,
};
use crate::shell::{
    Interaction, PENDING_STAGE_CHAT, call_status, host_call, host_store, open_ticket, ticket_operations, with_ticket,
};
use crate::{MobileApp, TicketActionKind, store};

/// The ticket the Ticket screen has open, and what the user has done there.
pub(crate) struct OpenTicket {
    pub(crate) project: String,
    pub(crate) ticket: TicketId,
    /// The stage the user selected; `None` follows the ticket's current stage.
    pub(crate) stage: Option<u32>,
    /// How the last action on the ticket went.
    pub(crate) outcome: HostStatus,
    /// The task or review the user drilled into.
    pub(crate) detail: Option<Detail>,
    pub(crate) task_detail: Option<Detail>,
    pub(crate) review_detail: Option<Detail>,
    pub(crate) review_finding: Option<hades::reviews::FindingId>,
    /// The host could not return the ticket.
    pub(crate) failed: bool,
    /// The setup approval sheet is open.
    pub(crate) setup: bool,
}

impl OpenTicket {
    pub(crate) fn new(project: String, ticket: TicketId) -> Self {
        Self {
            project,
            ticket,
            stage: None,
            outcome: HostStatus::Idle,
            detail: None,
            task_detail: None,
            review_detail: None,
            review_finding: None,
            failed: false,
            setup: false,
        }
    }

    /// The stage the screen shows.
    pub(crate) fn selected(&self, detail: &TicketDetail) -> u32 {
        self.stage.unwrap_or(detail.view.ticket.current_stage)
    }
}

/// A ticket's detail, as the store holds it.
pub(crate) fn held(store: &Store, ticket: &TicketId) -> Option<Arc<TicketDetail>> {
    store.ticket(ticket)?.detail
}

/// The actions offered on `stage`: only the ticket's current stage offers any.
pub(crate) fn actions(detail: &TicketDetail, stage: u32) -> Vec<TicketAction> {
    if stage == detail.view.ticket.current_stage {
        hermes::ticket_actions(&detail.view)
    } else {
        Vec::new()
    }
}

/// The filed documents `stage` reads or writes: ID, title and slot description.
pub(crate) fn documents<'a>(
    detail: &'a TicketDetail,
    stage: u32,
    bundle: &'a TicketBundleRetrievedOutput,
) -> impl Iterator<Item = (String, &'a str, &'a str)> {
    let setup = detail
        .view
        .ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage)
        .and_then(|entry| match &entry.definition {
            SequenceDefinition::Stage { stage } => stage.workbook.as_ref(),
            SequenceDefinition::Publication { .. } => None,
        });
    bundle
        .bundle
        .slots
        .iter()
        .filter(move |entry| {
            setup.is_some_and(|setup| setup.read.contains(&entry.slot.kind) || setup.write.contains(&entry.slot.kind))
        })
        .flat_map(|entry| {
            entry.documents.iter().map(|document| {
                (
                    document.document_id.0.to_string(),
                    document.title.as_str(),
                    entry.slot.description.as_str(),
                )
            })
        })
}

fn row(id: &str, title: &str, detail: &str) -> crate::TicketRow {
    crate::TicketRow {
        id: id.into(),
        row: crate::MobileRow {
            title: title.into(),
            detail: detail.into(),
            opens: true,
            ..Default::default()
        },
    }
}

/// Labels and enabled state for ranked actions; the first approval is the filled one.
fn ranked_actions(app: &MobileApp, actions: &[TicketAction], connected: bool) -> Vec<crate::TicketAction> {
    use crate::TicketActionKind as Kind;
    let labels = app.global::<crate::MobileLabels>();
    let mut filled = false;
    actions
        .iter()
        .filter_map(|action| {
            let (kind, label) = match action {
                TicketAction::ApproveSetup => (Kind::ApproveSetup, labels.get_ticket_approve_setup()),
                TicketAction::Approve => (Kind::Approve, labels.get_ticket_approve()),
                TicketAction::GiveDirection => (Kind::GiveDirection, labels.get_ticket_give_direction()),
                TicketAction::Start => (Kind::Start, labels.get_ticket_start()),
                TicketAction::OpenChat(_) => (Kind::OpenChat, labels.get_ticket_open_chat()),
                TicketAction::Reopen => (Kind::Reopen, labels.get_ticket_reopen()),
                TicketAction::Archive => (Kind::Archive, labels.get_ticket_archive()),
                TicketAction::Cancel => (Kind::Cancel, labels.get_ticket_cancel()),
                // The ticket is already open, and it is what Inspect would show.
                TicketAction::OpenTicket | TicketAction::Inspect => return None,
            };
            let primary = !filled && connected && matches!(kind, Kind::Approve | Kind::ApproveSetup);
            filled |= primary;
            Some(crate::TicketAction {
                kind,
                label,
                enabled: connected,
                reason: eligibility_reason(app, &Eligibility::Eligible, connected),
                filled: primary,
            })
        })
        .collect()
}

fn stage_actions(app: &MobileApp, detail: &TicketDetail, number: u32, connected: bool) -> Vec<crate::TicketAction> {
    let mut actions = ranked_actions(app, &actions(detail, number), connected);
    let ticket = &detail.view.ticket;
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == number)
    else {
        return actions;
    };
    if detail.archived
        || ticket.state != TicketState::Active
        || number != ticket.current_stage
        || !matches!(entry.definition, SequenceDefinition::Stage { .. })
    {
        return actions;
    }
    let labels = app.global::<crate::MobileLabels>();
    if hermes::approvable(detail)
        && !actions
            .iter()
            .any(|action| action.kind == TicketActionKind::Approve)
    {
        let at = actions
            .iter()
            .take_while(|action| action.kind == TicketActionKind::ApproveSetup)
            .count();
        actions.insert(
            at,
            crate::TicketAction {
                kind: TicketActionKind::Approve,
                label: labels.get_ticket_approve(),
                enabled: connected,
                reason: eligibility_reason(app, &Eligibility::Eligible, connected),
                filled: connected && at == 0,
            },
        );
    }
    for (kind, label, offered) in [
        (
            TicketActionKind::VoteNo,
            labels.get_ticket_gate_vote_no(),
            entry.execution_id.is_some(),
        ),
        (TicketActionKind::OverrideGate, labels.get_ticket_gate_override(), true),
    ] {
        if offered {
            actions.push(crate::TicketAction {
                kind,
                label,
                enabled: connected,
                reason: eligibility_reason(app, &Eligibility::Eligible, connected),
                filled: false,
            });
        }
    }
    actions
}

/// The Ticket screen's open ticket and retained row models.
#[derive(Default)]
pub(crate) struct Ticket {
    pub(crate) open: Option<OpenTicket>,
    stages: Rc<VecModel<crate::TicketStage>>,
    stage_track: Rc<VecModel<crate::StageItem>>,
    rows: Nested<crate::TicketRow>,
    detail: Nested<crate::ChatPageRow>,
    setup: Rc<VecModel<crate::MobileRow>>,
}

impl Ticket {
    pub(crate) fn model(&self, app: &MobileApp, store: Option<&Store>, connected: bool) -> crate::TicketViewModel {
        let Some(open) = &self.open else {
            return Default::default();
        };
        let (mutation_status, mutation_reason) = status_reason(&open.outcome);
        let mut model = crate::TicketViewModel {
            identity: open.ticket.0.clone().into(),
            project_id: open.project.clone().into(),
            status: crate::LoadStatus::Loading,
            rename_enabled: connected,
            rename_reason: eligibility_reason(app, &Eligibility::Eligible, connected),
            mutation_status,
            mutation_reason,
            stages: ModelRc::from(self.stages.clone()),
            stage_track: ModelRc::from(self.stage_track.clone()),
            ..Default::default()
        };
        let Some(detail) = store.and_then(|store| held(store, &open.ticket)) else {
            self.stages.set_vec(Vec::new());
            self.stage_track.set_vec(Vec::new());
            if open.failed
                || store
                    .and_then(Store::tickets)
                    .is_some_and(|listed| listed.is_err())
            {
                model.status = crate::LoadStatus::ErrorWithRetry;
                model.reason = reason_value(HostReason::HostError);
            }
            return model;
        };
        let view = &detail.view;
        let ticket = &view.ticket;
        let selected = open.selected(&detail);
        model.selected_phase_upcoming = ticket
            .entries
            .iter()
            .any(|entry| entry.stage_number == selected && entry.status == EntryStatus::Upcoming);
        let items = stage_line(view, selected);
        self.stages.set_vec(
            items
                .iter()
                .zip(&ticket.entries)
                .map(|(item, entry)| {
                    let mut stage = crate::TicketStage {
                        stage: item.clone(),
                        ..Default::default()
                    };
                    if let Some(store) = store.filter(|_| entry.stage_number == selected) {
                        self.fill_stage(app, store, &detail, selected, &mut stage);
                    }
                    stage
                })
                .collect::<Vec<_>>(),
        );
        let menu = if selected == ticket.current_stage {
            stage_actions(app, &detail, selected, connected)
        } else {
            ranked_actions(app, &hermes::ticket_actions(&detail.view), connected)
        };
        for entry in menu {
            match entry.kind {
                TicketActionKind::Approve => model.approve = entry,
                TicketActionKind::Cancel => model.cancel = entry,
                TicketActionKind::VoteNo => model.vote_no = entry,
                TicketActionKind::OverrideGate => model.override_gate = entry,
                _ => {}
            }
        }
        model.status = crate::LoadStatus::Populated;
        if let Some(store) = store {
            let runs = store::build_runs(&open.ticket, None);
            let held = runs.held(store);
            model.builds_status = load_status(&read_status(&held, connected && runs.failed(store)));
            model.builds = cached(
                &self.rows,
                &[open.ticket.0.as_str(), "builds"].join(":"),
                held.iter()
                    .flat_map(|answer| answer.runs.iter())
                    .take(5)
                    .map(|run| {
                        let run = crate::chat_pages::run_row(app, run);
                        crate::TicketRow {
                            id: run.id,
                            row: crate::MobileRow {
                                mark: run.mark,
                                title: run.title,
                                detail: run.detail,
                                opens: true,
                            },
                        }
                    })
                    .collect(),
            );
            model.detail = page_detail(app, &self.detail, open.detail.as_ref(), store, &open.ticket);
        }
        if open.setup {
            let question = store::workspace_setup(&open.project);
            let held = store.and_then(|store| question.held(store));
            model.setup_open = true;
            model.setup_enabled = connected && held.is_some();
            model.setup_status = load_status(&read_status(&held, store.is_some_and(|store| question.failed(store))));
            self.setup.set_vec(
                held.iter()
                    .flat_map(|setup| store::pending_setup(setup))
                    .map(|command| crate::MobileRow {
                        title: command.command.clone().into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            );
            model.setup_commands = ModelRc::from(self.setup.clone());
        }
        model.project = view.project_name.clone().into();
        model.project_id = ticket.project_id.0.clone().into();
        model.title = ticket.title.clone().into();
        model.tags = ticket.tags.join(" · ").into();
        model.mark = items
            .iter()
            .find(|item| item.current)
            .map_or(crate::StateMark::None, |item| item.mark);
        model.current_index = items
            .iter()
            .position(|item| item.selected)
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or_default();
        self.stage_track.set_vec(items);
        model
    }

    /// The selected stage's tasks, reviews and workbook documents.
    fn fill_stage(
        &self,
        app: &MobileApp,
        store: &Store,
        detail: &TicketDetail,
        number: u32,
        stage: &mut crate::TicketStage,
    ) {
        let id = &detail.view.ticket.id;
        let key = |section: &str| [section, &id.0, &number.to_string()].join(":");
        let labels = app.global::<crate::MobileLabels>();
        let labels = &labels;
        let decisions = detail
            .view
            .ticket
            .entries
            .iter()
            .position(|entry| entry.stage_number == number)
            .and_then(|index| detail.view.gates.get(index))
            .and_then(Option::as_ref);
        stage.gate_decisions = ModelRc::new(VecModel::from(
            decisions
                .into_iter()
                .flat_map(|gate| {
                    let decisions = gate.history.iter().map(|decision| &decision.kind);
                    let votes = gate
                        .progress
                        .iter()
                        .flat_map(|progress| &progress.votes)
                        .map(|vote| match vote.decision {
                            VoteDecision::Yes => &DecisionKind::Approval,
                            VoteDecision::No => &DecisionKind::Decline,
                        });
                    let mut shown_approval = false;
                    decisions
                        .chain(votes)
                        .filter_map(move |decision| match decision {
                            DecisionKind::Approval if std::mem::replace(&mut shown_approval, true) => None,
                            DecisionKind::Approval => Some(labels.get_ticket_gate_approved()),
                            DecisionKind::Decline => Some(labels.get_ticket_gate_refused()),
                            DecisionKind::Override => Some(labels.get_ticket_gate_overridden()),
                        })
                })
                .collect::<Vec<_>>(),
        ));
        let tasks = store::stage_tasks(id, number);
        let held = tasks.held(store);
        stage.tasks_status = load_status(&read_status(&held, tasks.failed(store)));
        stage.tasks = cached(
            &self.rows,
            &key("tasks"),
            held.iter()
                .flat_map(|output| &output.tasks.tasks)
                .map(|task| {
                    row(
                        &task.id.0.to_string(),
                        &task.title,
                        &wire(serde_json::to_value(task.progress)),
                    )
                })
                .collect(),
        );
        let reviews = store::reviews(id);
        let held = reviews.held(store);
        stage.reviews_status = load_status(&read_status(&held, reviews.failed(store)));
        stage.reviews = cached(
            &self.rows,
            &key("reviews"),
            crate::chat_pages::review_tree(
                &held
                    .iter()
                    .flat_map(|output| &output.reviews)
                    .filter(|review| review.stage_number == Some(number))
                    .collect::<Vec<_>>(),
                &Default::default(),
            )
            .into_iter()
            .map(|item| crate::TicketRow {
                id: item.id,
                row: crate::MobileRow {
                    mark: item.mark,
                    title: item.title,
                    detail: item.detail,
                    opens: true,
                },
            })
            .collect(),
        );
        let bundle = store::bundle(id);
        let held = bundle.held(store);
        stage.workbook_status = load_status(&read_status(&held, bundle.failed(store)));
        stage.workbook = cached(
            &self.rows,
            &key("workbooks"),
            held.iter()
                .flat_map(|bundle| documents(detail, number, bundle))
                .map(|(id, title, slot)| row(&id, title, slot))
                .collect(),
        );
    }
}

impl Interaction {
    pub(crate) fn bind_ticket(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_action(move |kind, stage| {
            if let Ok(stage) = u32::try_from(stage) {
                this.ticket_action(&weak, kind, stage);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_selected_stage(move |stage| {
            let (Ok(stage), Some(app)) = (u32::try_from(stage), weak.upgrade()) else {
                return;
            };
            with_ticket(&app, |open| {
                open.stage = Some(stage);
                open.detail = None;
                open.task_detail = None;
                open.review_detail = None;
                open.review_finding = None;
            });
            if let Some((id, session)) = host_store().and_then(|store| {
                let id = open_ticket(|open| open.ticket.clone())?;
                let detail = held(&store, &id)?;
                let entry = detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number == stage)?;
                Some((id, entry.session_id))
            }) {
                app.invoke_attach_overview_chat(
                    id.0.into(),
                    session
                        .map(|session| session.to_string())
                        .unwrap_or_default()
                        .into(),
                );
            }
            this.refresh(&app);
        });
        // A task or review of the selected stage opens as a drill-in on the Ticket screen.
        let drill = {
            let (this, weak) = (self.clone(), app.as_weak());
            move |stage: i32, detail: Detail| {
                let Some(app) = weak.upgrade() else { return };
                let shown = host_store()
                    .zip(open_ticket(|open| open.ticket.clone()))
                    .and_then(|(store, id)| self::held(&store, &id))
                    .and_then(|held| open_ticket(|open| open.selected(&held)));
                if shown.map(i64::from) == Some(i64::from(stage)) {
                    with_ticket(&app, |open| open.detail = Some(detail));
                    this.refresh(&app);
                }
            }
        };
        app.on_ticket_open_task({
            let drill = drill.clone();
            move |stage, id| {
                if let Ok(id) = id.parse() {
                    drill(stage, Detail::Task(id));
                }
            }
        });
        let weak = app.as_weak();
        app.on_ticket_back_detail(move || {
            if let Some(app) = weak.upgrade() {
                with_ticket(&app, |open| open.detail = None);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_retry(move || {
            let Some(app) = weak.upgrade() else { return };
            if let (Some(store), Some(ticket)) = (host_store(), open_ticket(|open| open.ticket.clone())) {
                store.refresh();
                store.refresh_ticket(ticket);
            }
            this.refresh(&app);
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_retry_section(move |_, _| {
            if let Some(app) = weak.upgrade() {
                this.refresh(&app);
            }
        });
        let weak = app.as_weak();
        app.on_ticket_retry_mutation(move || {
            // A failed action is not replayed: its outcome is cleared and the user acts again.
            if let Some(app) = weak.upgrade() {
                with_ticket(&app, |open| open.outcome = HostStatus::Idle);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_rename(move |title| {
            let title = title.to_string();
            this.ticket_act(&weak, |client, ticket_id| async move {
                let input = hades::ticket::RenameTicketInput { ticket_id, title };
                host_call(&client, ticket_operations(), "renameTicket", input).await
            });
        });
        let weak = app.as_weak();
        app.on_ticket_cancel_setup(move || {
            if let Some(app) = weak.upgrade() {
                with_ticket(&app, |open| open.setup = false);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_ticket_approve_setup(move || this.approve_setup(&weak));
        let weak = app.as_weak();
        app.on_ticket_open_workbook(move |stage, id| {
            let held = host_store();
            let project = held
                .as_ref()
                .zip(open_ticket(|open| open.ticket.clone()))
                .and_then(|(store, ticket)| {
                    let detail = self::held(store, &ticket)?;
                    let bundle = store::bundle(&ticket).held(store)?;
                    let stage = u32::try_from(stage).ok()?;
                    let listed = self::documents(&detail, stage, &bundle).any(|(document, ..)| document == id.as_str());
                    listed.then(|| detail.view.ticket.project_id.0.clone())
                });
            if let (Some(project), Some(app)) = (project, weak.upgrade()) {
                app.invoke_navigate_file(project.into(), id);
            }
        });
    }

    /// Approves every setup command the sheet lists, then launches the phase that waited on
    /// them. A command that appeared meanwhile fails the launch, and the sheet lists it next time.
    fn approve_setup(&self, app: &Weak<MobileApp>) {
        let listed = host_store()
            .zip(open_ticket(|open| open.project.clone()))
            .and_then(|(store, project)| {
                let setup = store::workspace_setup(&project).held(&store)?;
                let commands: Vec<_> = store::pending_setup(&setup)
                    .map(|command| command.command.clone())
                    .collect();
                Some((project, commands))
            });
        let (Some((project, commands)), Some(shown)) = (listed, app.upgrade()) else {
            return;
        };
        with_ticket(&shown, |open| open.setup = false);
        self.ticket_act(app, |client, ticket_id| async move {
            for command in commands {
                let call = Call::ApproveSetupCommand {
                    project_id: project.clone(),
                    command,
                };
                if let Err(error) = client.request(call).await {
                    return call_status(Err(error));
                }
            }
            if let Some(store) = client.store() {
                store.invalidate(Scope::Project, &project);
            }
            let input = hades::ticket::LaunchCurrentStageInput { ticket_id };
            host_call(&client, ticket_operations(), "launchCurrentStage", input).await
        });
    }

    /// Runs one action on the open ticket and shows how it went.
    fn ticket_act<Fut>(&self, app: &Weak<MobileApp>, action: impl FnOnce(PipeClient, TicketId) -> Fut)
    where
        Fut: Future<Output = HostStatus> + Send + 'static,
    {
        let (Some(app), Some(client)) = (app.upgrade(), self.client()) else {
            return;
        };
        let Some(id) = with_ticket(&app, |open| {
            open.outcome = HostStatus::Loading;
            open.ticket.clone()
        }) else {
            return;
        };
        let (weak, action) = (app.as_weak(), action(client.clone(), id.clone()));
        self.runtime.spawn(async move {
            let status = action.await;
            if let Some(store) = client.store() {
                store.invalidate(Scope::Ticket, &id.0);
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                with_ticket(&app, |open| {
                    if open.ticket == id {
                        open.outcome = status;
                    }
                });
            });
        });
    }

    /// Runs one of the open ticket's actions, when the ticket offers it now. `stage` is the
    /// stage the tap was made on, which must still be the one shown.
    fn ticket_action(&self, app: &Weak<MobileApp>, kind: TicketActionKind, stage: u32) {
        let detail = host_store()
            .zip(open_ticket(|open| open.ticket.clone()))
            .and_then(|(store, id)| self::held(&store, &id));
        let Some(detail) = detail.filter(|detail| open_ticket(|open| open.selected(detail)) == Some(stage)) else {
            return;
        };
        // The menu offers the ticket's actions whichever stage is shown.
        let offered = hermes::ticket_actions(&detail.view);
        // Giving direction happens in the stage's conversation.
        let converses = matches!(kind, TicketActionKind::OpenChat)
            || (matches!(kind, TicketActionKind::GiveDirection) && offered.contains(&TicketAction::GiveDirection));
        match kind {
            _ if converses => {
                let session = offered.iter().find_map(|action| match action {
                    TicketAction::OpenChat(session) => Some(*session),
                    _ => None,
                });
                if let (Some(session), Some(app)) = (session, app.upgrade()) {
                    let current = &detail.view.ticket;
                    PENDING_STAGE_CHAT.with(|pending| {
                        *pending.borrow_mut() = Some((current.id.clone(), session, current.current_stage))
                    });
                    app.invoke_navigate_chat(
                        current.project_id.0.clone().into(),
                        current.id.0.clone().into(),
                        session.to_string().into(),
                    );
                }
            }
            TicketActionKind::Approve => {
                if let Some(target) = hermes::approval(&detail) {
                    self.ticket_act(app, |client, _| async move {
                        let call = Call::ApproveStage {
                            ticket_id: target.ticket_id,
                            stage_number: target.stage_number,
                            run: target.run,
                            destination_override: None,
                            prepared_message_edit: None,
                        };
                        call_status(client.request(call).await.map(|_| ()))
                    });
                }
            }
            TicketActionKind::VoteNo | TicketActionKind::OverrideGate if stage == detail.view.ticket.current_stage => {
                let call = match kind {
                    TicketActionKind::VoteNo => detail
                        .view
                        .ticket
                        .entries
                        .iter()
                        .find(|entry| entry.stage_number == stage)
                        .and_then(|entry| entry.execution_id)
                        .map(|execution_id| Call::VoteNo {
                            ticket_id: detail.view.ticket.id.clone(),
                            stage_number: stage,
                            execution_id,
                        }),
                    _ => Some(Call::OverrideGate {
                        ticket_id: detail.view.ticket.id.clone(),
                        stage_number: stage,
                    }),
                };
                if let Some(call) = call {
                    self.ticket_act(app, |client, _| async move {
                        call_status(client.request(call).await.map(|_| ()))
                    });
                }
            }
            TicketActionKind::Archive if offered.contains(&TicketAction::Archive) => {
                self.ticket_act(app, |client, ticket_id| async move {
                    call_status(
                        client
                            .request(Call::ArchiveTicket { ticket_id })
                            .await
                            .map(|_| ()),
                    )
                });
            }
            TicketActionKind::Cancel if offered.contains(&TicketAction::Cancel) => {
                self.ticket_act(app, |client, ticket_id| async move {
                    call_status(
                        client
                            .request(Call::CancelTicket { ticket_id })
                            .await
                            .map(|_| ()),
                    )
                });
            }
            TicketActionKind::ApproveSetup if offered.contains(&TicketAction::ApproveSetup) => {
                if let Some(app) = app.upgrade() {
                    with_ticket(&app, |open| open.setup = true);
                    self.refresh(&app);
                }
            }
            TicketActionKind::Reopen if offered.contains(&TicketAction::Reopen) => {
                self.ticket_act(app, |client, ticket_id| async move {
                    let Some(store) = client.store() else {
                        return HostStatus::ErrorWithRetry(HostReason::TransportUnavailable);
                    };
                    match store.reopen_ticket(ticket_id).await {
                        Ok(()) => HostStatus::Populated,
                        Err(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
                    }
                });
            }
            TicketActionKind::Start if offered.contains(&TicketAction::Start) => {
                self.ticket_act(app, |client, ticket_id| async move {
                    let input = hades::ticket::LaunchCurrentStageInput { ticket_id };
                    host_call(&client, ticket_operations(), "launchCurrentStage", input).await
                });
            }
            _ => {}
        }
    }
}
