//! The Chat screen's other tabs: Workbooks, Tasks, Reviews and Builds, and their drill-ins,
//! shaped from the answers the store holds for the conversation's ticket stage.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use hades::reviews::{
    DecisionKind, EffectiveState, FindingId, ReviewDetail, ReviewFieldValue, ReviewId, ReviewResult, ReviewSummary,
};
use hades::tasks::{TaskId, TaskProgress};
use hades::ticket::{BuildRun, BuildRunState, SequenceDefinition, TicketId, TicketState};
use hades::workshop::build_questions;
use hermes::{Call, Held, PipeClient, Store};
use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use uuid::Uuid;

use crate::chat::{Detail, OpenChat};
use crate::common::{
    Eligibility, HostStatus, Nested, Rows, cached, eligibility_reason, eligible, load_status, relative_time, wire,
};
use crate::shell::{Interaction, SCREENS, call_status, chat, host_store, open_ticket, reshow, with_ticket};
use crate::store;
use crate::ticket::OpenTicket;
use crate::{ChatPageRow, LoadStatus, MobileApp, StateMark};

struct BuildPrompt {
    ticket: TicketId,
    stage: u32,
    build_id: Uuid,
    answers: BTreeMap<String, String>,
}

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

pub(crate) fn review_tree(reviews: &[&ReviewSummary], expanded: &HashSet<ReviewId>) -> Vec<ChatPageRow> {
    let ids: HashSet<_> = reviews.iter().map(|review| review.id).collect();
    let mut children = HashMap::<_, Vec<_>>::new();
    for &review in reviews {
        children
            .entry(review.child_of.filter(|id| ids.contains(id)))
            .or_default()
            .push(review);
    }
    let mut stack: Vec<_> = children
        .remove(&None)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|review| (review, 0))
        .collect();
    let mut rows = Vec::new();
    while let Some((review, depth)) = stack.pop() {
        let preview = review
            .request
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        let mut item = row(
            &review.id.0.to_string(),
            preview,
            &field_label(&wire(serde_json::to_value(review.result))),
        );
        item.depth = depth;
        item.has_children = children.contains_key(&Some(review.id));
        item.expanded = item.has_children && expanded.contains(&review.id);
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
        if item.expanded
            && let Some(branch) = children.remove(&Some(review.id))
        {
            stack.extend(branch.into_iter().rev().map(|child| (child, depth + 1)));
        }
        rows.push(item);
    }
    rows
}

#[cfg(test)]
mod review_tree_tests {
    use std::collections::HashSet;

    use hades::reviews::{ReviewId, ReviewResult, ReviewSummary};
    use uuid::Uuid;

    use super::review_tree;

    fn review(id: u128, parent: Option<ReviewId>) -> ReviewSummary {
        ReviewSummary {
            id: ReviewId(Uuid::from_u128(id)),
            child_of: parent,
            stage_number: Some(1),
            request: id.to_string(),
            result: ReviewResult::Pending,
            requested_at: 0,
            finalized_at: None,
            finding_total: 0,
            finding_terminal: 0,
            resolved: false,
        }
    }

    #[test]
    fn branches_hide_descendants_until_each_parent_is_expanded() {
        let root = review(1, None);
        let child = review(2, Some(root.id));
        let grandchild = review(3, Some(child.id));
        let reviews = [&grandchild, &child, &root];
        let collapsed = review_tree(&reviews, &HashSet::from([child.id]));
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].title.as_str(), "1");
        assert!(collapsed[0].has_children);

        let open = review_tree(&reviews, &HashSet::from([root.id, child.id]));
        let visible = open
            .iter()
            .map(|item| (item.title.as_str(), item.depth))
            .collect::<Vec<_>>();
        assert_eq!(visible, [("1", 0), ("2", 1), ("3", 2)]);
    }
}

pub(crate) fn run_row(app: &MobileApp, run: &BuildRun) -> ChatPageRow {
    let state = wire(serde_json::to_value(run.state));
    let time = relative_time(app, run.started_at.saturating_mul(1_000));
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
    reviews: Rc<VecModel<ChatPageRow>>,
    expanded_reviews: HashSet<ReviewId>,
    review_mutation: Option<(ReviewId, HostStatus)>,
    builds: Rc<VecModel<crate::BuildDefinition>>,
    tasks_by_dependency: Rows<String, ChatPageRow>,
    tasks_by_title: Rows<String, ChatPageRow>,
    runs: Rows<String, ChatPageRow>,
    stdout: Rows<String, crate::OutputLine>,
    stderr: Rows<String, crate::OutputLine>,
    nested: Nested<ChatPageRow>,
    selected_run: Option<(TicketId, Uuid)>,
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
        self.reviews.set_vec(Vec::new());
        self.builds.set_vec(Vec::new());
        self.bind(app);
        app.set_page_task_detail(Default::default());
        app.set_page_review_detail(Default::default());
        app.set_page_run_detail(Default::default());
        app.set_page_statuses(ModelRc::new(VecModel::from(vec![LoadStatus::Idle; 4])));
        app.set_page_can_create_review(false);
        app.set_page_can_cancel_run(false);
    }

    fn bind(&self, app: &MobileApp) {
        app.set_page_slots(ModelRc::from(self.slots.clone()));
        app.set_page_loaded_workbooks(ModelRc::from(self.loaded.clone()));
        app.set_page_reviews(ModelRc::from(self.reviews.clone()));
        app.set_page_builds(ModelRc::from(self.builds.clone()));
    }

    pub(crate) fn show(
        &mut self,
        app: &MobileApp,
        open: Option<&OpenChat>,
        overview: Option<&OpenTicket>,
        store: Option<&Store>,
        client: Option<&PipeClient>,
        connected: bool,
    ) {
        let context = store.and_then(|store| {
            let overview = overview?;
            let detail = crate::ticket::held(store, &overview.ticket)?;
            let stage = overview.selected(&detail);
            Some((
                store,
                &overview.project,
                &overview.ticket,
                stage,
                stage == detail.view.ticket.current_stage,
            ))
        });
        let Some((store, project, ticket, stage, current)) = context else {
            app.set_page_builds_other_phase(false);
            self.clear(app);
            return;
        };
        app.set_page_builds_other_phase(!current);
        app.set_page_statuses(ModelRc::new(VecModel::from(vec![
            status(&store::bundle(ticket), store),
            status(&store::stage_tasks(ticket, stage), store),
            status(&store::reviews(ticket), store),
            status(&store::build_runs(ticket, None), store),
        ])));
        self.show_tasks(app, store, ticket, stage);
        let review_list = store::reviews(ticket).held(store);
        let phase_reviews = review_list
            .iter()
            .flat_map(|output| &output.reviews)
            .filter(|review| review.stage_number == Some(stage))
            .collect::<Vec<_>>();
        self.reviews
            .set_vec(review_tree(&phase_reviews, &self.expanded_reviews));
        let can_mutate = connected && current && open.is_some();
        app.set_page_can_create_review(can_mutate);
        app.set_page_create_review_reason(eligibility_reason(
            app,
            if current {
                &Eligibility::Eligible
            } else {
                &Eligibility::NotReady
            },
            connected,
        ));
        self.show_builds(app, open, store, client, (project, ticket, stage), can_mutate);
        app.set_page_mutation_status(open.map_or(LoadStatus::Idle, |open| load_status(&open.page_outcome)));
        app.set_page_mutation_message(Default::default());
        self.show_workbooks(project, store, ticket, stage);
        self.bind(app);
        let run_detail = self.run_detail(ticket);
        app.set_page_task_detail(page_detail(
            app,
            &self.nested,
            overview.and_then(|open| open.task_detail.as_ref()),
            store,
            ticket,
        ));
        let selected = overview
            .and_then(|open| open.review_detail.as_ref())
            .filter(
                |detail| matches!(detail, Detail::Review(id) if phase_reviews.iter().any(|review| review.id.0 == *id)),
            );
        let finding = overview.and_then(|open| open.review_finding);
        let mut review = page_detail_with_finding(app, &self.nested, selected, store, ticket, finding);
        review.review_editable &= connected;
        if !connected {
            review.review_finalize_label = Default::default();
        }
        app.set_page_review_status(match (selected, &self.review_mutation) {
            (Some(Detail::Review(id)), Some((held, status))) if *id == held.0 => load_status(status),
            _ => LoadStatus::Idle,
        });
        app.set_page_review_detail(review);
        app.set_page_run_detail(page_detail(app, &self.nested, run_detail.as_ref(), store, ticket));
    }

    fn run_detail(&self, ticket: &TicketId) -> Option<Detail> {
        self.selected_run
            .as_ref()
            .and_then(|(owner, run)| (owner == ticket).then_some(Detail::Run(*run)))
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
        open: Option<&OpenChat>,
        store: &Store,
        client: Option<&PipeClient>,
        scope: (&str, &TicketId, u32),
        connected: bool,
    ) {
        let (project, ticket, stage) = scope;
        let starting = open.is_some_and(|open| matches!(open.page_outcome, HostStatus::Loading));
        let run = if starting {
            Eligibility::NotReady
        } else {
            Eligibility::Eligible
        };
        self.builds.set_vec(
            store::builds(project)
                .held(store)
                .iter()
                .flat_map(|output| &output.builds)
                .map(|build| crate::BuildDefinition {
                    row: row(&build.work_item_id, &build.name, ""),
                    can_run: eligible(&run, connected),
                })
                .collect::<Vec<_>>(),
        );
        app.set_page_runs(
            self.runs.set(
                store::build_runs(ticket, None)
                    .held(store)
                    .iter()
                    .flat_map(|runs| runs.iter())
                    .filter(|run| run.stage_number == Some(stage))
                    .map(|run| (run.run_id.to_string(), run_row(app, run)))
                    .collect(),
            ),
        );
        let selected = match self.run_detail(ticket) {
            Some(Detail::Run(id)) => store::build_run(ticket, id, None)
                .held(store)
                .map(|run| (id, run)),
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

    /// The stage's document slots and the workbooks loaded for it.
    fn show_workbooks(&self, project: &str, store: &Store, ticket: &TicketId, stage: u32) {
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
                            &["slot", &ticket.0, &stage.to_string(), kind].join(":"),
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
        let catalog = store::workbooks(project).held(store);
        let mut loaded = Vec::new();
        for book in catalog.iter().flat_map(|output| &output.workbooks) {
            let id = book.id.to_string();
            let own =
                book.level == hades::project::WorkbookLevel::Project && book.project_id.as_deref() == Some(project);
            let is_loaded = definition.is_some_and(|stage| stage.global_workbooks.contains(&book.id))
                || (own && named.contains(id.as_str()));
            if !is_loaded {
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
            loaded.push(crate::WorkbookGroup {
                row: row(&id, &book.name, &book.description),
                files: cached(&self.nested, &["workbook", &id].join(":"), files),
            });
        }
        self.loaded.set_vec(loaded);
    }
}

/// A drill-in, if one is open, as a titled list of rows; `nested` keeps its row model.
pub(crate) fn page_detail(
    app: &MobileApp,
    nested: &Nested<ChatPageRow>,
    detail: Option<&Detail>,
    store: &Store,
    ticket: &TicketId,
) -> crate::PageDetail {
    page_detail_with_finding(app, nested, detail, store, ticket, None)
}

fn page_detail_with_finding(
    app: &MobileApp,
    nested: &Nested<ChatPageRow>,
    detail: Option<&Detail>,
    store: &Store,
    ticket: &TicketId,
    finding: Option<FindingId>,
) -> crate::PageDetail {
    let (kind, id, shown) = match detail {
        Some(Detail::Task(id)) => {
            let question = store::stage_task(ticket, TaskId(*id));
            let shown = question.held(store).map(|output| {
                let task = &output.detail.task;
                let stage_tasks = store::stage_tasks(ticket, output.detail.stage_number).held(store);
                let catalog = store
                    .ticket(ticket)
                    .and_then(|held| store::workbooks(&held.view.ticket.project_id.0).held(store));
                let rows = task
                    .payload
                    .iter()
                    .flat_map(|(name, value)| {
                        let kind = stage_tasks.as_ref().and_then(|output| {
                            output
                                .tasks
                                .fields_for(task.kind)
                                .iter()
                                .find(|field| &field.name == name)
                                .map(|field| field.kind)
                        });
                        if let (Some(hades::tasks::TaskFieldKind::FileList), Some(paths)) = (kind, value.as_array()) {
                            return paths
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .enumerate()
                                .map(|(index, path)| {
                                    let label = if index == 0 { field_label(name) } else { String::new() };
                                    file_detail_row(&label, path)
                                })
                                .collect::<Vec<_>>();
                        }
                        if let (Some(hades::tasks::TaskFieldKind::Workbooks), Some(ids)) = (kind, value.as_array()) {
                            return ids
                                .iter()
                                .filter_map(|id| id.as_str()?.trim().parse::<Uuid>().ok())
                                .enumerate()
                                .map(|(index, id)| {
                                    let label = if index == 0 { field_label(name) } else { String::new() };
                                    task_workbook_row(
                                        app,
                                        store,
                                        &output.detail,
                                        catalog
                                            .as_deref()
                                            .map(|catalog| catalog.workbooks.as_slice()),
                                        &label,
                                        id,
                                    )
                                })
                                .collect();
                        }
                        let text = detail_value(value);
                        (!text.trim().is_empty())
                            .then(|| row("", &field_label(name), &text))
                            .into_iter()
                            .collect()
                    })
                    .collect();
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
                    review_rows(&labels, &output.detail, finding),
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
    let id = finding
        .filter(|_| kind == "detail-review")
        .map_or_else(|| id.to_string(), |id| id.0.to_string());
    let review = match detail {
        Some(Detail::Review(id)) => store::review(ticket, ReviewId(*id)).held(store),
        _ => None,
    };
    let pending = review
        .as_ref()
        .is_some_and(|review| review.detail.result == ReviewResult::Pending)
        && store
            .ticket(ticket)
            .is_some_and(|held| held.view.ticket.state == TicketState::Active);
    let review_editable = pending
        && review
            .as_ref()
            .is_some_and(|review| review.detail.child_of.is_none());
    let labels = app.global::<crate::MobileLabels>();
    let review_finalize_label = review
        .as_ref()
        .filter(|review| finding.is_none() && pending && !review.detail.awaiting_children)
        .and_then(|review| {
            if review.detail.child_of.is_some() {
                Some(labels.get_reviews_defer())
            } else if review.detail.findings.iter().all(|item| {
                !matches!(
                    item.finding.effective,
                    EffectiveState::Undecided | EffectiveState::Outstanding
                )
            }) {
                Some(labels.get_reviews_finalize())
            } else {
                None
            }
        })
        .unwrap_or_default();
    let (title, status, mut rows) = match shown {
        Ok((title, rows)) => (title, LoadStatus::Populated, rows),
        Err(true) => (String::new(), LoadStatus::ErrorWithRetry, Vec::new()),
        Err(false) => (String::new(), LoadStatus::Loading, Vec::new()),
    };
    if kind != "detail-run" {
        let theme = app.global::<crate::MobileTheme>();
        for item in &mut rows {
            if item.link.is_empty() && item.workbook_id.is_empty() && !item.detail.is_empty() {
                item.markdown = ModelRc::new(VecModel::from(crate::chat::chat_markdown(
                    item.detail.as_str(),
                    theme.get_warning(),
                    theme.get_highlight_string(),
                )));
            }
        }
    }
    crate::PageDetail {
        review: kind == "detail-review",
        review_editable,
        review_finalize_label,
        title: title.into(),
        status,
        rows: cached(nested, &[kind, id.as_str()].join(":"), rows),
        id: id.into(),
        ..Default::default()
    }
}

fn file_detail_row(label: &str, path: &str) -> ChatPageRow {
    ChatPageRow {
        link: path.into(),
        ..row("", label, path)
    }
}

fn task_workbook_row(
    app: &MobileApp,
    store: &Store,
    task: &hades::tasks::StageTaskDetail,
    catalog: Option<&[hades::project::Workbook]>,
    label: &str,
    id: Uuid,
) -> ChatPageRow {
    let labels = app.global::<crate::MobileLabels>();
    let theme = app.global::<crate::MobileTheme>();
    let file = |title: &str, text: &str| crate::DetailWorkbookFile {
        title: title.into(),
        markdown: ModelRc::new(VecModel::from(crate::chat::chat_markdown(
            text,
            theme.get_warning(),
            theme.get_highlight_string(),
        ))),
    };
    let bundle = store::bundle(&task.ticket_id).held(store);
    let project = store
        .ticket(&task.ticket_id)
        .map(|held| held.view.ticket.project_id.0.clone());
    let (name, files): (slint::SharedString, Vec<crate::DetailWorkbookFile>) =
        if bundle.is_some_and(|output| output.bundle.workbook_id == Some(id)) {
            (
                labels.get_workbooks_ticket(),
                task.filed
                    .iter()
                    .map(|doc| file(&doc.title, &doc.content))
                    .collect(),
            )
        } else if let Some(book) = catalog.into_iter().flatten().find(|book| {
            book.id == id
                && (book.level == hades::project::WorkbookLevel::Global
                    || (project.is_some() && book.project_id == project))
        }) {
            let contents = task.workbooks.docs.iter().chain(&task.workbooks.exemplars);
            let files = book
                .files
                .iter()
                .filter_map(|entry| {
                    contents
                        .clone()
                        .find(|text| text.file == entry.file)
                        .map(|text| file(&text.file.path, &text.text))
                })
                .collect();
            (book.name.as_str().into(), files)
        } else {
            return row("", label, labels.get_workbooks_unavailable().as_str());
        };
    ChatPageRow {
        workbook_id: id.to_string().into(),
        workbook_files: ModelRc::new(VecModel::from(files)),
        ..row("", label, name.as_str())
    }
}

fn field_label(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut chars = name.chars();
    chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn detail_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(detail_value)
            .collect::<Vec<_>>()
            .join("\n"),
        value => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

fn review_rows(
    labels: &crate::MobileLabels<'_>,
    review: &ReviewDetail,
    selected: Option<FindingId>,
) -> Vec<ChatPageRow> {
    let mut verdict = row("", &field_label(&wire(serde_json::to_value(review.result))), "");
    verdict.mark = review_mark(review.result);
    let mut rows = if selected.is_none() {
        vec![verdict, row("", &labels.get_reviews_request(), &review.request)]
    } else {
        Vec::new()
    };
    if review.findings.is_empty() {
        rows.push(row("", &labels.get_reviews_no_findings(), ""));
    }
    for (index, item) in review.findings.iter().enumerate() {
        let finding = &item.finding;
        let number = item.finding_number.unwrap_or(index + 1);
        let prefix = if number < 10 { "0" } else { "" };
        let title = [labels.get_reviews_finding().as_str(), " ", prefix, &number.to_string()].concat();
        let decision = field_label(&wire(serde_json::to_value(finding.effective)));
        if selected.is_none() {
            let mut words = finding.title.split_whitespace();
            let preview = words.by_ref().take(3).collect::<Vec<_>>().join(" ");
            let suffix = if words.next().is_some() { "…" } else { "" };
            rows.push(row(
                &finding.id.0.to_string(),
                &[title.as_str(), ": ", &preview, suffix].concat(),
                &decision,
            ));
            continue;
        }
        if selected != Some(finding.id) {
            continue;
        }
        let mut heading = row(&finding.id.0.to_string(), &title, "");
        heading.detail_heading = true;
        rows.push(heading);
        rows.push(row("", "", &decision));
        rows.push(row("", &labels.get_reviews_finding(), &finding.title));
        let standard_fields = [
            ("expected", labels.get_reviews_expected(), &finding.expected),
            ("actual", labels.get_reviews_actual(), &finding.actual),
            ("impact", labels.get_reviews_impact(), &finding.impact),
            ("risk", labels.get_reviews_risk(), &finding.risk),
            ("evidence", labels.get_reviews_evidence(), &finding.evidence),
        ];
        for (_, label, value) in &standard_fields {
            if !value.is_empty() {
                rows.push(row("", label, value));
            }
        }
        for (name, value) in &finding.fields {
            match value {
                ReviewFieldValue::Text(value)
                    if !value.is_empty()
                        && !standard_fields
                            .iter()
                            .any(|(key, _, standard)| name.eq_ignore_ascii_case(key) && value == *standard) =>
                {
                    rows.push(row("", &field_label(name), value));
                }
                ReviewFieldValue::Locations(locations) => {
                    for location in locations {
                        let line = location
                            .start_line
                            .map(|line| ["#L", &line.to_string()].concat())
                            .unwrap_or_default();
                        rows.push(file_detail_row(
                            &field_label(name),
                            &[location.path.as_str(), &line].concat(),
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    rows
}

fn review_in_selected_phase(id: ReviewId) -> bool {
    let Some(store) = host_store() else { return false };
    open_ticket(|open| {
        let Some(detail) = crate::ticket::held(&store, &open.ticket) else {
            return false;
        };
        let stage = open.selected(&detail);
        store::reviews(&open.ticket)
            .held(&store)
            .is_some_and(|output| {
                output
                    .reviews
                    .iter()
                    .any(|review| review.id == id && review.stage_number == Some(stage))
            })
    })
    .unwrap_or(false)
}

impl Interaction {
    fn mutate_review(
        &self,
        app: &MobileApp,
        decided: Option<FindingId>,
        action: impl FnOnce(TicketId, ReviewId) -> Call,
    ) {
        let Some((ticket, review)) = open_ticket(|open| match &open.review_detail {
            Some(Detail::Review(id)) => Some((open.ticket.clone(), ReviewId(*id))),
            _ => None,
        })
        .flatten() else {
            return;
        };
        if !review_in_selected_phase(review) {
            return;
        }
        let Some(client) = self.client() else { return };
        let next = decided.and_then(|id| {
            let store = host_store()?;
            let detail = store::review(&ticket, review).held(&store)?;
            let findings = &detail.detail.findings;
            let start = findings.iter().position(|item| item.finding.id == id)?;
            findings
                .iter()
                .cycle()
                .skip(start + 1)
                .take(findings.len() - 1)
                .find(|item| {
                    matches!(
                        item.finding.effective,
                        EffectiveState::Undecided | EffectiveState::Outstanding
                    )
                })
                .map(|item| item.finding.id)
        });
        let busy = SCREENS.with(|screens| {
            let mut screens = screens.borrow_mut();
            let status = &mut screens.chat_pages.review_mutation;
            if matches!(status, Some((_, HostStatus::Loading))) {
                return true;
            }
            *status = Some((review, HostStatus::Loading));
            false
        });
        if busy {
            return;
        }
        reshow(app);
        let call = action(ticket.clone(), review);
        let (weak, this) = (app.as_weak(), self.clone());
        self.runtime.spawn(async move {
            let result = client.request(call).await;
            let saved = result.is_ok();
            let status = call_status(result.map(|_| ()));
            if let Some(store) = client.store() {
                store.invalidate(hermes::Scope::Ticket, &ticket.0);
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                SCREENS.with(|screens| screens.borrow_mut().chat_pages.review_mutation = Some((review, status)));
                if let Some(id) = decided.filter(|_| saved) {
                    with_ticket(&app, |open| {
                        if open.ticket == ticket
                            && matches!(open.review_detail, Some(Detail::Review(current)) if current == review.0)
                            && open.review_finding == Some(id)
                        {
                            open.review_finding = next;
                        }
                    });
                } else {
                    reshow(&app);
                }
                this.refresh_chat(3);
            });
        });
    }

    /// Asks the host what the open conversation and its current tab show. The store holds
    /// each answer, so asking again reads only what changed.
    pub(crate) fn refresh_chat(&self, tab: i32) {
        let open = SCREENS.with(|screens| {
            let screens = screens.borrow();
            let open = screens.chat.open.as_ref();
            let overview = screens.ticket.open.as_ref();
            let project = open
                .map(|open| &open.project)
                .or_else(|| overview.map(|open| &open.project))?;
            Some((
                open.map(|open| open.session),
                project.clone(),
                overview.map(|open| open.ticket.clone()),
                overview.and_then(|open| open.stage),
                overview.and_then(|open| match tab {
                    3 => open.task_detail.clone(),
                    4 => open.review_detail.clone(),
                    5 => screens.chat_pages.run_detail(&open.ticket),
                    _ => None,
                }),
            ))
        });
        let (Some((session, project, ticket, stage, detail)), Some(client)) = (open, self.client()) else {
            return;
        };
        let state = self.state.clone();
        self.runtime.spawn(async move {
            let Some(store) = client.store() else { return };
            // Let the host feed answer first. Loading saved history while the feed is attaching
            // can replay the live provider's transcript on both screens.
            if let Some(session) = session {
                let has_live_history = client.bridge().is_some_and(|bridge| {
                    bridge
                        .read_session(session, |held| !held.events.is_empty())
                        .is_ok_and(|live| live == Some(true))
                });
                let live = client.chat_live(session);
                if live.transcript_ready && live.refused.is_none() && !has_live_history {
                    let _ = store::session_page(session, None).ask(&store).await;
                    state.touch();
                }
                let _ = tokio::join!(
                    store::config_options(session).ask(&store),
                    store::session_modes(session).ask(&store),
                    store::team_catalog().ask(&store),
                );
                state.touch();
            }
            if tab == 2 && ticket.is_none() && !project.is_empty() {
                let _ = store::workbooks(&project).ask(&store).await;
            }
            let Some(ticket) = ticket else { return };
            let Ok(held) = store.ticket_detail(&ticket).await else {
                return;
            };
            let stage = stage.unwrap_or(held.view.ticket.current_stage);
            match tab {
                2 => {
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
                3 => {
                    let _ = store::stage_tasks(&ticket, stage).ask(&store).await;
                }
                4 => {
                    let _ = store::reviews(&ticket).ask(&store).await;
                }
                5 => {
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
                        store::workbooks(&project).ask(&store),
                        store::bundle(&ticket).ask(&store),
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
    fn open_detail(&self, app: &Weak<MobileApp>, tab: i32, detail: Option<Detail>) {
        if let Some(app) = app.upgrade() {
            if tab == 4 {
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    let mutation = &mut screens.chat_pages.review_mutation;
                    if !matches!(mutation, Some((_, HostStatus::Loading))) {
                        *mutation = None;
                    }
                });
            }
            with_ticket(&app, |open| match tab {
                3 => open.task_detail = detail,
                4 => {
                    open.review_detail = detail;
                    open.review_finding = None;
                }
                _ => {}
            });
            self.refresh_chat(tab);
        }
    }

    /// Sends one pipe call for the ticket stage the open conversation belongs to.
    fn page_call(&self, app: &Weak<MobileApp>, call: impl FnOnce(TicketId, u32) -> Call) {
        let target = host_store().and_then(|store| {
            let (ticket, stage) = chat(|open| open.ticket_stage(&store)).flatten()?;
            (store.ticket(&ticket)?.view.ticket.current_stage == stage).then_some((ticket, stage))
        });
        self.call(app, true, |_| target.map(|(ticket, stage)| call(ticket, stage)));
    }

    pub(crate) fn bind_pages(&self, app: &MobileApp) {
        let weak = app.as_weak();
        app.on_page_toggle_review(move |id| {
            let (Ok(id), Some(app)) = (id.parse::<Uuid>(), weak.upgrade()) else {
                return;
            };
            SCREENS.with(|screens| {
                let mut screens = screens.borrow_mut();
                let expanded = &mut screens.chat_pages.expanded_reviews;
                if !expanded.remove(&ReviewId(id)) {
                    expanded.insert(ReviewId(id));
                }
            });
            reshow(&app);
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_decide_finding(move |id, intent, reason| {
            let (Ok(id), Some(app)) = (id.parse::<Uuid>(), weak.upgrade()) else {
                return;
            };
            let decision = match intent.as_str() {
                "fix" => DecisionKind::Fix,
                "no-fix" => DecisionKind::NoFix,
                "reject" => DecisionKind::Reject,
                "modify" if !reason.trim().is_empty() => DecisionKind::Modify,
                _ => return,
            };
            let reason = (decision == DecisionKind::Modify).then(|| reason.trim().to_owned());
            let id = FindingId(id);
            if open_ticket(|open| open.review_finding) != Some(Some(id)) {
                return;
            }
            this.mutate_review(&app, Some(id), |_, _| Call::DecideFindingAsUser {
                finding_id: id,
                decision,
                reason,
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_finalize_review(move || {
            if let Some(app) = weak.upgrade() {
                this.mutate_review(&app, None, |ticket_id, review_id| Call::FinalizeReviewAsUser {
                    ticket_id,
                    review_id,
                });
            }
        });
        let this = self.clone();
        let weak = app.as_weak();
        app.on_chat_tab_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                this.refresh(&app);
            }
        });
        let this = self.clone();
        app.on_page_retry(move |page| this.refresh_chat(page));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_open_task(move |id| {
            if let Ok(id) = id.parse() {
                this.open_detail(&weak, 3, Some(Detail::Task(id)));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_open_review(move |id| {
            if let Ok(id) = id.parse()
                && review_in_selected_phase(ReviewId(id))
            {
                this.open_detail(&weak, 4, Some(Detail::Review(id)));
            }
        });
        let weak = app.as_weak();
        app.on_page_open_finding(move |id| {
            if let (Ok(id), Some(app)) = (id.parse(), weak.upgrade()) {
                with_ticket(&app, |open| open.review_finding = Some(FindingId(id)));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_select_run(move |id| {
            let Ok(run) = id.parse() else { return };
            if let Some(ticket) = open_ticket(|open| open.ticket.clone()) {
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    screens.chat_pages.selected_run = Some((ticket.clone(), run));
                    if let Some(app) = weak.upgrade() {
                        screens.reshow(&app);
                    }
                });
                this.run(|client| async move { client.follow_build(ticket, run).await });
                this.refresh_chat(5);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_back_detail(move || {
            let Some(app) = weak.upgrade() else { return };
            if app.get_current_chat_tab() == 5 {
                SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    screens.chat_pages.selected_run = None;
                    screens.reshow(&app);
                });
            } else if app.get_current_chat_tab() == 3 && open_ticket(|open| open.review_finding.is_some()) == Some(true)
            {
                with_ticket(&app, |open| open.review_finding = None);
            } else {
                this.open_detail(&weak, app.get_current_chat_tab(), None);
            }
        });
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
        self.bind_build_prompt(app);
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_cancel_run(move |id| {
            let Ok(run_id) = id.parse() else { return };
            this.page_call(&weak, |_, _| Call::CancelBuildRun { run_id });
        });
    }

    fn bind_build_prompt(&self, app: &MobileApp) {
        let pending = Rc::new(RefCell::new(None::<BuildPrompt>));
        let (this, weak, draft) = (self.clone(), app.as_weak(), pending.clone());
        app.on_page_run_build(move |id| {
            let (Ok(build_id), Some(app), Some(store)) = (id.parse(), weak.upgrade(), host_store()) else {
                return;
            };
            let Some((ticket, stage)) = chat(|open| open.ticket_stage(&store)).flatten() else {
                return;
            };
            let Some(view) = store
                .ticket(&ticket)
                .filter(|view| view.view.ticket.current_stage == stage)
            else {
                return;
            };
            let Some(builds) = store::builds(&view.view.ticket.project_id.0).held(&store) else {
                return;
            };
            let Some(build) = builds
                .builds
                .iter()
                .find(|build| build.work_item_id == id.as_str())
            else {
                return;
            };
            let questions = build_questions(&build.steps);
            if questions.is_empty() {
                this.page_call(&weak, |ticket_id, _| Call::RunBuildAsUser {
                    ticket_id,
                    build_id,
                    answers: BTreeMap::new(),
                });
            } else {
                let answers = questions
                    .iter()
                    .map(|question| (question.clone(), String::new()))
                    .collect();
                *draft.borrow_mut() = Some(BuildPrompt {
                    ticket,
                    stage,
                    build_id,
                    answers,
                });
                app.set_build_prompt_title(build.name.clone().into());
                app.set_build_prompt_questions(ModelRc::new(VecModel::from(
                    questions
                        .into_iter()
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>(),
                )));
            }
        });
        let draft = pending.clone();
        app.on_build_prompt_edit(move |question, value| {
            if let Some(prompt) = draft.borrow_mut().as_mut()
                && let Some(answer) = prompt.answers.get_mut(question.as_str())
            {
                *answer = value.to_string();
            }
        });
        let draft = pending.clone();
        app.on_build_prompt_cancel(move || {
            draft.borrow_mut().take();
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_build_prompt_submit(move || {
            let Some(prompt) = pending.borrow_mut().take() else {
                return;
            };
            let target = host_store().and_then(|store| {
                let (ticket, stage) = chat(|open| open.ticket_stage(&store)).flatten()?;
                (ticket == prompt.ticket
                    && stage == prompt.stage
                    && store.ticket(&ticket)?.view.ticket.current_stage == stage)
                    .then_some(ticket)
            });
            this.call(&weak, true, |_| {
                target.map(|ticket_id| Call::RunBuildAsUser {
                    ticket_id,
                    build_id: prompt.build_id,
                    answers: prompt.answers,
                })
            });
        });
    }
}
