//! The Chat screen's other tabs: Workbooks, Tasks, Reviews and Builds, and their drill-ins,
//! shaped from the answers the store holds for the conversation's ticket stage.

use std::collections::HashSet;
use std::rc::Rc;

use hades::reviews::{ReviewDetail, ReviewFieldValue, ReviewId, ReviewResult};
use hades::tasks::{TaskId, TaskProgress};
use hades::ticket::{BuildRun, BuildRunState, SequenceDefinition, TicketId};
use hermes::{Call, Held, PipeClient, Store};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::chat::{Detail, OpenChat};
use crate::common::{
    Eligibility, HostStatus, Nested, Rows, cached, eligibility_reason, eligible, load_status, relative_time, wire,
};
use crate::shell::{Interaction, SCREENS, chat, host_store, with_chat};
use crate::store;
use crate::{ChatPageRow, LoadStatus, MobileApp, StateMark};

fn row(id: &str, title: &str, detail: &str) -> ChatPageRow {
    ChatPageRow {
        id: id.into(),
        title: title.into(),
        detail: detail.into(),
        ..Default::default()
    }
}

fn review_mark(result: ReviewResult) -> StateMark {
    match result {
        ReviewResult::Pending | ReviewResult::DeferredToParent => StateMark::Waiting,
        ReviewResult::Pass => StateMark::Passed,
        ReviewResult::Fail => StateMark::Failed,
    }
}

fn run_row(app: &MobileApp, run: &BuildRun) -> ChatPageRow {
    let state = wire(serde_json::to_value(run.state));
    let time = relative_time(app, run.started_at);
    let detail = if time.is_empty() {
        state
    } else {
        [state.as_str(), time.as_str()].join(" · ")
    };
    ChatPageRow {
        mark: match run.state {
            BuildRunState::Running => crate::StateMark::Active,
            BuildRunState::Succeeded => crate::StateMark::Passed,
            BuildRunState::Failed => crate::StateMark::Failed,
        },
        ..row(&run.run_id.to_string(), &run.build_name, &detail)
    }
}

/// Whether the store holds an answer, the read failed, or it is still being read.
fn status<T: Send + Sync + 'static, E: 'static>(question: &Held<T, E>, store: &Store) -> LoadStatus {
    match question.held(store) {
        Some(_) => LoadStatus::Populated,
        None if question.failed(store) => LoadStatus::ErrorWithRetry,
        None => LoadStatus::Loading,
    }
}

/// The retained row models of the Chat tabs.
#[derive(Default)]
pub(crate) struct ChatPages {
    slots: Rc<VecModel<crate::WorkbookSlot>>,
    loaded: Rc<VecModel<crate::WorkbookGroup>>,
    other: Rc<VecModel<crate::WorkbookGroup>>,
    reviews: Rc<VecModel<ChatPageRow>>,
    builds: Rc<VecModel<crate::BuildDefinition>>,
    tasks_by_dependency: Rows<String, ChatPageRow>,
    tasks_by_title: Rows<String, ChatPageRow>,
    runs: Rows<String, ChatPageRow>,
    stdout: Rows<String, crate::OutputLine>,
    stderr: Rows<String, crate::OutputLine>,
    nested: Nested<ChatPageRow>,
}

impl ChatPages {
    /// Empties every tab when no ticket conversation is open.
    fn clear(&mut self, app: &MobileApp) {
        app.set_page_tasks_by_dependency(self.tasks_by_dependency.set(Vec::new()));
        app.set_page_tasks_by_title(self.tasks_by_title.set(Vec::new()));
        app.set_page_runs(self.runs.set(Vec::new()));
        app.set_page_stdout_lines(self.stdout.set(Vec::new()));
        app.set_page_stderr_lines(self.stderr.set(Vec::new()));
        self.slots.set_vec(Vec::new());
        self.loaded.set_vec(Vec::new());
        self.other.set_vec(Vec::new());
        self.reviews.set_vec(Vec::new());
        self.builds.set_vec(Vec::new());
        self.bind(app);
        app.set_page_detail(Default::default());
        app.set_page_status(LoadStatus::Idle);
        app.set_page_can_create_review(false);
        app.set_page_can_cancel_run(false);
    }

    fn bind(&self, app: &MobileApp) {
        app.set_page_slots(ModelRc::from(self.slots.clone()));
        app.set_page_loaded_workbooks(ModelRc::from(self.loaded.clone()));
        app.set_page_other_workbooks(ModelRc::from(self.other.clone()));
        app.set_page_reviews(ModelRc::from(self.reviews.clone()));
        app.set_page_builds(ModelRc::from(self.builds.clone()));
    }

    pub(crate) fn show(
        &mut self,
        app: &MobileApp,
        open: Option<&OpenChat>,
        store: Option<&Store>,
        client: Option<&PipeClient>,
        connected: bool,
    ) {
        let context = open
            .zip(store)
            .and_then(|(open, store)| Some((open, store, open.ticket_stage(store)?)));
        let Some((open, store, (ticket, stage))) = context else {
            self.clear(app);
            return;
        };
        app.set_page_status(match app.get_current_chat_tab() {
            1 => status(&store::bundle(&ticket), store),
            2 => status(&store::stage_tasks(&ticket, stage), store),
            3 => status(&store::reviews(&ticket), store),
            4 => status(&store::build_runs(&ticket, None), store),
            _ => LoadStatus::Populated,
        });
        self.show_tasks(app, store, &ticket, stage);
        self.reviews.set_vec(
            store::reviews(&ticket)
                .held(store)
                .iter()
                .flat_map(|output| &output.reviews)
                .filter(|review| review.stage_number == Some(stage))
                .map(|review| {
                    let mut item = row(
                        &review.id.0.to_string(),
                        &review.request,
                        &wire(serde_json::to_value(review.result)),
                    );
                    item.point_only = review.child_of.is_some();
                    item.mark = if !item.point_only {
                        review_mark(review.result)
                    } else if review.finding_total == 0 {
                        StateMark::Approval
                    } else if review.finding_terminal == review.finding_total {
                        StateMark::Passed
                    } else {
                        StateMark::Decision
                    };
                    item
                })
                .collect::<Vec<_>>(),
        );
        app.set_page_can_create_review(connected);
        app.set_page_create_review_reason(eligibility_reason(app, &Eligibility::Eligible, connected));
        self.show_builds(app, open, store, client, &ticket, connected);
        app.set_page_mutation_status(load_status(&open.page_outcome));
        app.set_page_mutation_message(Default::default());
        self.show_workbooks(open, store, &ticket, stage);
        self.bind(app);
        app.set_page_detail(page_detail(
            app,
            &self.nested,
            open.detail.as_ref(),
            store,
            &ticket,
            &open.project,
        ));
    }

    fn show_tasks(&mut self, app: &MobileApp, store: &Store, ticket: &TicketId, stage: u32) {
        let held = store::stage_tasks(ticket, stage).held(store);
        let mut rows = held
            .iter()
            .flat_map(|output| &output.tasks.tasks)
            .map(|task| {
                let id = task.id.0.to_string();
                let state = wire(serde_json::to_value(task.progress));
                let mut item = row(&id, &task.title, &state);
                item.mark = match task.progress {
                    TaskProgress::Pending => StateMark::Upcoming,
                    TaskProgress::Claimed => StateMark::Active,
                    TaskProgress::Submitted => StateMark::Approval,
                    TaskProgress::Approved | TaskProgress::Completed => StateMark::Passed,
                    TaskProgress::Cancelled => StateMark::Cancelled,
                };
                (id, item)
            })
            .collect::<Vec<_>>();
        app.set_page_tasks_by_dependency(self.tasks_by_dependency.set(rows.clone()));
        rows.sort_by(|a, b| a.1.title.cmp(&b.1.title));
        app.set_page_tasks_by_title(self.tasks_by_title.set(rows));
    }

    fn show_builds(
        &mut self,
        app: &MobileApp,
        open: &OpenChat,
        store: &Store,
        client: Option<&PipeClient>,
        ticket: &TicketId,
        connected: bool,
    ) {
        let run = if matches!(open.page_outcome, HostStatus::Loading) {
            Eligibility::NotReady
        } else {
            Eligibility::Eligible
        };
        self.builds.set_vec(
            store::builds(&open.project)
                .held(store)
                .iter()
                .flat_map(|output| &output.builds)
                .map(|build| {
                    let commands = build
                        .steps
                        .iter()
                        .map(|step| step.command.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    crate::BuildDefinition {
                        row: row(&build.work_item_id, &build.name, &commands),
                        can_run: eligible(&run, connected),
                        reason: eligibility_reason(app, &run, connected),
                    }
                })
                .collect::<Vec<_>>(),
        );
        app.set_page_runs(
            self.runs.set(
                store::build_runs(ticket, None)
                    .held(store)
                    .iter()
                    .flat_map(|runs| runs.iter())
                    .map(|run| (run.run_id.to_string(), run_row(app, run)))
                    .collect(),
            ),
        );
        let selected = match &open.detail {
            Some(Detail::Run(id)) => store::build_run(ticket, *id, None)
                .held(store)
                .map(|run| (*id, run)),
            _ => None,
        };
        let output = selected
            .as_ref()
            .and_then(|(id, _)| client?.build_output(*id));
        let lines = |text: Option<&String>| {
            text.filter(|text| !text.is_empty())
                .map(|text| {
                    let line = crate::OutputLine {
                        id: "0".into(),
                        text: text.clone().into(),
                    };
                    (String::new(), line)
                })
                .into_iter()
                .collect()
        };
        app.set_page_stdout_lines(
            self.stdout
                .set(lines(output.as_ref().map(|output| &output.stdout))),
        );
        app.set_page_stderr_lines(
            self.stderr
                .set(lines(output.as_ref().map(|output| &output.stderr))),
        );
        let cancel = match &selected {
            Some((_, run)) if matches!(run.state, BuildRunState::Running) => Eligibility::Eligible,
            _ => Eligibility::NoActiveTurn,
        };
        app.set_page_can_cancel_run(selected.is_some() && eligible(&cancel, connected));
        app.set_page_cancel_run_reason(match selected {
            Some(_) => eligibility_reason(app, &cancel, connected),
            None => Default::default(),
        });
    }

    /// The stage's document slots, the workbooks loaded for it, and the project's other workbooks.
    fn show_workbooks(&self, open: &OpenChat, store: &Store, ticket: &TicketId, stage: u32) {
        let detail = store.ticket(ticket).and_then(|held| held.detail);
        let definition = detail.as_ref().and_then(|detail| {
            let entries = &detail.view.ticket.entries;
            match &entries
                .iter()
                .find(|entry| entry.stage_number == stage)?
                .definition
            {
                SequenceDefinition::Stage { stage } => Some(stage),
                SequenceDefinition::Publication { .. } => None,
            }
        });
        let setup = definition.and_then(|stage| stage.workbook.as_ref());
        let schema = setup.and_then(|setup| store::workbook_schema(ticket, setup.schema_id).held(store));
        let described = schema.as_ref().and_then(|output| {
            output
                .revisions
                .iter()
                .find(|revision| revision.revision == output.schema.current_revision)
        });
        let bundle = store::bundle(ticket).held(store);
        let kinds = setup
            .into_iter()
            .flat_map(|setup| setup.write.iter().chain(&setup.read))
            .filter(|kind| kind.as_str() != hades::documents::GALLERY_ACCESS);
        self.slots.set_vec(
            kinds
                .map(|kind| {
                    let description = described
                        .and_then(|revision| revision.entries.iter().find(|entry| &entry.kind == kind))
                        .map(|entry| entry.description.as_str())
                        .unwrap_or_default();
                    let documents: Vec<_> = bundle
                        .iter()
                        .flat_map(|output| &output.bundle.slots)
                        .filter(|entry| &entry.slot.kind == kind)
                        .flat_map(|entry| &entry.documents)
                        .map(|document| row(&document.document_id.0.to_string(), &document.title, ""))
                        .collect();
                    let mut slot = row("", kind, description);
                    if bundle.is_some() {
                        slot.mark = if documents.is_empty() {
                            StateMark::Waiting
                        } else {
                            StateMark::Passed
                        };
                    }
                    crate::WorkbookSlot {
                        row: slot,
                        documents: cached(
                            &self.nested,
                            &["slot", &open.session.to_string(), kind].join(":"),
                            documents,
                        ),
                    }
                })
                .collect::<Vec<_>>(),
        );
        let tasks = store::stage_tasks(ticket, stage).held(store);
        let mut named = HashSet::new();
        if let Some(output) = &tasks {
            for task in &output.tasks.tasks {
                let fields = output.tasks.fields_for(task.kind);
                for field in fields
                    .iter()
                    .filter(|field| field.kind == hades::tasks::TaskFieldKind::Workbooks)
                {
                    let values = task
                        .payload
                        .get(&field.name)
                        .and_then(serde_json::Value::as_array);
                    named.extend(
                        values
                            .into_iter()
                            .flatten()
                            .filter_map(serde_json::Value::as_str),
                    );
                }
            }
        }
        let catalog = store::workbooks(&open.project).held(store);
        let (mut loaded, mut other) = (Vec::new(), Vec::new());
        for book in catalog.iter().flat_map(|output| &output.workbooks) {
            let id = book.id.to_string();
            let own = book.level == hades::project::WorkbookLevel::Project
                && book.project_id.as_deref() == Some(open.project.as_str());
            let is_loaded = definition.is_some_and(|stage| stage.global_workbooks.contains(&book.id))
                || (own && named.contains(id.as_str()));
            if !is_loaded && !own {
                continue;
            }
            let files = book
                .files
                .iter()
                .map(|file| {
                    let mut item = row(
                        &file.file.path,
                        &file.file.path,
                        &wire(serde_json::to_value(file.file.role)),
                    );
                    if file.broken {
                        item.mark = StateMark::Warning;
                    }
                    item
                })
                .collect();
            let group = crate::WorkbookGroup {
                row: row(&id, &book.name, &book.description),
                files: cached(&self.nested, &["workbook", &id].join(":"), files),
            };
            if is_loaded {
                loaded.push(group);
            } else {
                other.push(group);
            }
        }
        self.loaded.set_vec(loaded);
        self.other.set_vec(other);
    }
}

/// A drill-in, if one is open, as a titled list of rows; `nested` keeps its row model.
pub(crate) fn page_detail(
    app: &MobileApp,
    nested: &Nested<ChatPageRow>,
    detail: Option<&Detail>,
    store: &Store,
    ticket: &TicketId,
    project: &str,
) -> crate::PageDetail {
    let (kind, id, shown) = match detail {
        Some(Detail::Task(id)) => {
            let question = store::stage_task(ticket, TaskId(*id));
            let shown = question.held(store).map(|output| {
                let task = &output.detail.task;
                let plan = store::stage_tasks(ticket, output.detail.stage_number).held(store);
                let books = store::workbooks(project).held(store);
                let mut rows = Vec::new();
                for (name, value) in &task.payload {
                    let references = plan.as_ref().is_some_and(|plan| {
                        plan.tasks
                            .fields_for(task.kind)
                            .iter()
                            .any(|field| field.name == *name && field.kind == hades::tasks::TaskFieldKind::Workbooks)
                    });
                    if references && let Some(ids) = value.as_array().filter(|ids| !ids.is_empty()) {
                        for id in ids {
                            let book = books
                                .iter()
                                .flat_map(|catalog| &catalog.workbooks)
                                .find(|book| {
                                    id.as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) == Some(book.id)
                                });
                            let Some(book) = book else {
                                rows.push(row("", name, &field_text(id)));
                                continue;
                            };
                            let mut entry = row("", &book.name, &book.description);
                            entry.workbook_files = ModelRc::from(Rc::new(VecModel::from(
                                book.files
                                    .iter()
                                    .map(|file| {
                                        let text = output
                                            .detail
                                            .workbooks
                                            .docs
                                            .iter()
                                            .chain(&output.detail.workbooks.exemplars)
                                            .find(|resolved| resolved.file == file.file);
                                        crate::MobileRow {
                                            title: file.file.path.clone().into(),
                                            detail: text
                                                .map(|text| text.text.as_str())
                                                .unwrap_or_default()
                                                .into(),
                                            mark: if text.is_none() {
                                                StateMark::Warning
                                            } else {
                                                StateMark::None
                                            },
                                            ..Default::default()
                                        }
                                    })
                                    .collect::<Vec<_>>(),
                            )));
                            rows.push(entry);
                        }
                    } else {
                        rows.push(row("", name, &field_text(value)));
                    }
                }
                (task.title.clone(), rows)
            });
            ("detail-task", id, shown.ok_or_else(|| question.failed(store)))
        }
        Some(Detail::Review(id)) => {
            let question = store::review(ticket, ReviewId(*id));
            let shown = question.held(store).map(|output| {
                let labels = app.global::<crate::MobileLabels>();
                (
                    labels.get_ticket_reviews().to_string(),
                    review_rows(&labels, &output.detail),
                )
            });
            ("detail-review", id, shown.ok_or_else(|| question.failed(store)))
        }
        Some(Detail::Run(id)) => {
            let question = store::build_run(ticket, *id, None);
            let shown = question
                .held(store)
                .map(|run| (run.build_name.clone(), vec![run_row(app, &run)]));
            ("detail-run", id, shown.ok_or_else(|| question.failed(store)))
        }
        None => return crate::PageDetail::default(),
    };
    let id = id.to_string();
    let (title, status, rows) = match shown {
        Ok((title, rows)) => (title, LoadStatus::Populated, rows),
        Err(true) => (String::new(), LoadStatus::ErrorWithRetry, Vec::new()),
        Err(false) => (String::new(), LoadStatus::Loading, Vec::new()),
    };
    crate::PageDetail {
        review: kind == "detail-review",
        title: title.into(),
        status,
        rows: cached(nested, &[kind, id.as_str()].join(":"), rows),
        id: id.into(),
        ..Default::default()
    }
}

fn field_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => items.iter().map(field_text).collect::<Vec<_>>().join("\n"),
        other => other.to_string(),
    }
}

fn review_rows(labels: &crate::MobileLabels<'_>, review: &ReviewDetail) -> Vec<ChatPageRow> {
    let mut verdict = row("", &wire(serde_json::to_value(review.result)), "");
    verdict.mark = review_mark(review.result);
    let mut rows = vec![verdict, row("", &labels.get_reviews_request(), &review.request)];
    if review.findings.is_empty() {
        rows.push(row("", &labels.get_reviews_no_findings(), ""));
    }
    for item in &review.findings {
        let finding = &item.finding;
        rows.push(row("", &finding.title, &wire(serde_json::to_value(finding.effective))));
        for (label, value) in [
            (labels.get_reviews_expected(), &finding.expected),
            (labels.get_reviews_actual(), &finding.actual),
            (labels.get_reviews_impact(), &finding.impact),
            (labels.get_reviews_risk(), &finding.risk),
            (labels.get_reviews_evidence(), &finding.evidence),
        ] {
            if !value.is_empty() {
                rows.push(row("", &label, value));
            }
        }
        for (name, value) in &finding.fields {
            match value {
                ReviewFieldValue::Text(value) if !value.is_empty() => rows.push(row("", name, value)),
                ReviewFieldValue::Locations(locations) => {
                    for location in locations {
                        let line = location
                            .start_line
                            .map(|line| [":", &line.to_string()].concat())
                            .unwrap_or_default();
                        rows.push(row("", name, &[location.path.as_str(), &line].concat()));
                    }
                }
                _ => {}
            }
        }
    }
    rows
}

impl Interaction {
    /// Asks the host what the open conversation and its current tab show. The store holds
    /// each answer, so asking again reads only what changed.
    pub(crate) fn refresh_chat(&self, tab: i32) {
        let open = SCREENS.with(|screens| {
            let screens = screens.borrow();
            let open = screens.chat.open.as_ref()?;
            Some((
                open.session,
                open.project.clone(),
                open.ticket.clone(),
                open.stage,
                open.detail.clone(),
            ))
        });
        let (Some((session, project, ticket, stage, detail)), Some(client)) = (open, self.client()) else {
            return;
        };
        let state = self.state.clone();
        self.runtime.spawn(async move {
            let Some(store) = client.store() else { return };
            // A cold conversation may never deliver live history. Do not wait for the feed before
            // asking for its saved page; a retained live conversation already has what it needs.
            let has_live_history = client.bridge().is_some_and(|bridge| {
                bridge
                    .read_session(session, |held| held.is_ready() || !held.events.is_empty())
                    .is_ok_and(|live| live == Some(true))
            });
            if !has_live_history {
                let _ = store::session_page(session, None).ask(&store).await;
                state.touch();
            }
            let _ = tokio::join!(
                store::config_options(session).ask(&store),
                store::session_modes(session).ask(&store),
                store::team_catalog().ask(&store),
            );
            state.touch();
            if tab == 1 && ticket.is_none() && !project.is_empty() {
                let _ = store::workbooks(&project).ask(&store).await;
            }
            let Some(ticket) = ticket else { return };
            let Ok(held) = store.ticket_detail(&ticket).await else {
                return;
            };
            let stage = stage.unwrap_or(held.view.ticket.current_stage);
            match tab {
                1 => {
                    let schema = held
                        .view
                        .ticket
                        .entries
                        .iter()
                        .find(|entry| entry.stage_number == stage)
                        .and_then(|entry| match &entry.definition {
                            hades::ticket::SequenceDefinition::Stage { stage } => stage.workbook.as_ref(),
                            hades::ticket::SequenceDefinition::Publication { .. } => None,
                        })
                        .map(|setup| store::workbook_schema(&ticket, setup.schema_id));
                    let _ = tokio::join!(
                        store::bundle(&ticket).ask(&store),
                        store::workbooks(&project).ask(&store),
                        store::stage_tasks(&ticket, stage).ask(&store),
                        async {
                            if let Some(schema) = schema {
                                let _ = schema.ask(&store).await;
                            }
                        },
                    );
                }
                2 => {
                    let _ = store::stage_tasks(&ticket, stage).ask(&store).await;
                }
                3 => {
                    let _ = store::reviews(&ticket).ask(&store).await;
                }
                4 => {
                    let _ = tokio::join!(
                        store::builds(&project).ask(&store),
                        store::build_runs(&ticket, Some(&client)).ask(&store),
                    );
                }
                _ => {}
            }
            match detail {
                Some(Detail::Task(id)) => {
                    let _ = tokio::join!(
                        store::stage_task(&ticket, TaskId(id)).ask(&store),
                        store::workbooks(&project).ask(&store)
                    );
                }
                Some(Detail::Review(id)) => {
                    let _ = store::review(&ticket, ReviewId(id)).ask(&store).await;
                }
                Some(Detail::Run(id)) => {
                    let _ = store::build_run(&ticket, id, Some(&client))
                        .ask(&store)
                        .await;
                }
                None => {}
            }
            state.touch();
        });
    }

    /// Opens a drill-in on the current Chat tab and asks the host for it.
    fn open_detail(&self, app: &Weak<MobileApp>, detail: Option<Detail>) {
        if let Some(app) = app.upgrade() {
            with_chat(&app, |open| open.detail = detail);
            self.refresh_chat(app.get_current_chat_tab());
        }
    }

    /// Sends one pipe call for the ticket stage the open conversation belongs to.
    fn page_call(&self, app: &Weak<MobileApp>, call: impl FnOnce(TicketId, u32) -> Call) {
        let target = host_store().and_then(|store| chat(|open| open.ticket_stage(&store)).flatten());
        self.call(app, true, |_| target.map(|(ticket, stage)| call(ticket, stage)));
    }

    pub(crate) fn bind_pages(&self, app: &MobileApp) {
        let this = self.clone();
        app.on_chat_tab_changed(move |page| this.refresh_chat(page));
        let this = self.clone();
        app.on_page_retry(move |page| this.refresh_chat(page));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_open_task(move |id| {
            if let Ok(id) = id.parse() {
                this.open_detail(&weak, Some(Detail::Task(id)));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_open_review(move |id| {
            if let Ok(id) = id.parse() {
                this.open_detail(&weak, Some(Detail::Review(id)));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_select_run(move |id| {
            let Ok(run) = id.parse() else { return };
            if let Some(ticket) = chat(|open| open.ticket.clone()).flatten() {
                this.run(|client| async move { client.follow_build(ticket, run).await });
                this.open_detail(&weak, Some(Detail::Run(run)));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_back_detail(move || this.open_detail(&weak, None));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_new_review(move |request| {
            let request = request.to_string();
            this.page_call(&weak, |ticket_id, stage_number| Call::CreateReviewAsUser {
                ticket_id,
                stage_number,
                request,
                schema_id: None,
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_run_build(move |id| {
            let Ok(build_id) = id.parse() else { return };
            this.page_call(&weak, |ticket_id, _| Call::RunBuildAsUser { ticket_id, build_id });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_cancel_run(move |id| {
            let Ok(run_id) = id.parse() else { return };
            this.page_call(&weak, |_, _| Call::CancelBuildRun { run_id });
        });
    }
}
