//! Ticket file aggregation contracts.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use aves::runtime::ServiceReader;
use serde::{Deserialize, Serialize};

use crate::project::{
    FileEvidenceAttempt, LandingOutcome, ProjectFileNoteReason, ProjectFileState, ProjectSudoService,
    ReadTicketFileEvidenceInput, TicketFileEvidence,
};
use crate::tasks::{
    ReadTicketFileDeclarationsInput, TaskFileDeclaration, TaskProgress, TaskSudoService, declared_file_paths,
};

use super::settle::landing_outcome;
use super::types::{ArchivedTicketDetail, EntryStatus, StageLandingState, Ticket, TicketError, TicketId};

pub(super) struct FilesSources {
    pub(super) config_dir: PathBuf,
    pub(super) tasks: Option<ServiceReader<dyn TaskSudoService>>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
}

pub(super) enum TicketFilesSubject {
    Live(Box<Ticket>),
    Archived(Box<ArchivedTicketDetail>),
    Legacy(Box<Ticket>),
}

fn limitation(kind: TicketFileNoteKind, stage_number: Option<u32>) -> TicketFileNote {
    TicketFileNote {
        kind,
        stage_number,
        count: 1,
    }
}

/// Compose independent owner reads outside the Ticket actor's mailbox.
pub(super) async fn read_ticket_files(
    sources: FilesSources,
    subject: TicketFilesSubject,
    ticket_id: TicketId,
) -> Result<TicketFilesAggregate, TicketError> {
    let mut input = FoldInput {
        declarations: Vec::new(),
        omitted_paths: 0,
        evidence: TicketFileEvidence::default(),
        unrecorded_stages: Vec::new(),
        declarations_notes: Vec::new(),
        proven_before: Vec::new(),
    };
    let (ticket, archived, reopened, attempts) = match subject {
        TicketFilesSubject::Live(ticket) => {
            let mut attempts = Vec::new();
            for entry in &ticket.entries {
                if entry.execution_id.is_none() {
                    continue;
                }
                if entry.definition.user_workspace() {
                    input.unrecorded_stages.push(entry.stage_number);
                    continue;
                }
                if let (Some(flow), Some(execution)) = (entry.child_flow_id, entry.execution_id) {
                    if matches!(
                        landing_outcome(&sources.config_dir, execution).await?,
                        Some(LandingOutcome::Discarded)
                    ) {
                        continue;
                    }
                    attempts.push(FileEvidenceAttempt {
                        stage_number: entry.stage_number,
                        flow_id: flow.to_string(),
                        execution_id: execution.to_string(),
                    });
                }
            }
            match sources.tasks.as_ref().and_then(ServiceReader::get) {
                Some(tasks) => match tasks
                    .read_ticket_file_declarations(ReadTicketFileDeclarationsInput {
                        ticket_id: ticket_id.clone(),
                    })
                    .await
                {
                    Ok(output) => {
                        input.declarations = output.declarations;
                        input.omitted_paths = output.omitted_paths;
                    }
                    Err(_) => input
                        .declarations_notes
                        .push(limitation(TicketFileNoteKind::DeclarationsUnavailable, None)),
                },
                None => input
                    .declarations_notes
                    .push(limitation(TicketFileNoteKind::DeclarationsUnavailable, None)),
            }
            (Some(ticket), false, false, attempts)
        }
        TicketFilesSubject::Archived(archive) => {
            archived_declarations(&archive, &mut input);
            let reopened = !archive.reopen_history.is_empty();
            (
                Some(Box::new(archive.detail.view.ticket.clone())),
                true,
                reopened,
                Vec::new(),
            )
        }
        TicketFilesSubject::Legacy(ticket) => {
            input
                .declarations_notes
                .push(limitation(TicketFileNoteKind::DeclarationsUnavailable, None));
            (Some(ticket), true, false, Vec::new())
        }
    };
    if let Some(ticket) = ticket {
        match sources.project.get() {
            Some(project) => match project
                .read_ticket_file_evidence(ReadTicketFileEvidenceInput {
                    project_id: ticket.project_id.0.clone(),
                    ticket_id: ticket_id.0,
                    attempts,
                    declared_paths: input
                        .declarations
                        .iter()
                        .flat_map(|d| d.paths.iter().cloned())
                        .collect(),
                })
                .await
            {
                Ok(output) => input.evidence = output.evidence,
                Err(_) => input
                    .declarations_notes
                    .push(limitation(TicketFileNoteKind::EvidenceUnreadable, None)),
            },
            None => input
                .declarations_notes
                .push(limitation(TicketFileNoteKind::EvidenceUnreadable, None)),
        }
        input.proven_before = chronology(&ticket, &input.evidence, archived, reopened);
    } else {
        input
            .declarations_notes
            .push(limitation(TicketFileNoteKind::EvidenceUnreadable, None));
    }
    Ok(fold_ticket_files(input))
}

fn archived_declarations(archive: &ArchivedTicketDetail, input: &mut FoldInput) {
    if archive.tasks.is_empty() || archive.stage_plans.is_empty() {
        input
            .declarations_notes
            .push(limitation(TicketFileNoteKind::CoverageUnknown, None));
    }
    let mut fields = BTreeMap::new();
    for plan in &archive.stage_plans {
        let mut names = BTreeSet::new();
        for schema in [
            plan.plan.get("dynamic_schema"),
            plan.plan
                .get("affixed")
                .and_then(|value| value.get("schema")),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(name) = schema
                .get("capture_field")
                .and_then(serde_json::Value::as_str)
            {
                names.insert(name.to_owned());
            }
        }
        if names.len() == 1 {
            fields.insert(plan.stage, names.into_iter().next().expect("one field"));
        } else {
            input.declarations_notes.push(limitation(
                TicketFileNoteKind::DeclarationsUnavailable,
                Some(plan.stage),
            ));
        }
    }
    let mut used = false;
    for task in &archive.tasks {
        if matches!(task.progress.to_ascii_lowercase().as_str(), "cancelled" | "superseded") {
            continue;
        }
        let Some(stage) = task.stage else {
            input
                .declarations_notes
                .push(limitation(TicketFileNoteKind::DeclarationsUnavailable, None));
            continue;
        };
        let Some(field) = fields.get(&stage) else {
            if !archive.stage_plans.iter().any(|plan| plan.stage == stage) {
                input
                    .declarations_notes
                    .push(limitation(TicketFileNoteKind::DeclarationsUnavailable, Some(stage)));
            }
            continue;
        };
        let (paths, omitted) = declared_file_paths(&task.fields, field);
        input.omitted_paths = input.omitted_paths.saturating_add(omitted);
        used = true;
        input.declarations.push(TaskFileDeclaration {
            task_id: task.id.clone(),
            stage_number: stage,
            created_at_ms: task.created_at,
            updated_at_ms: task.updated_at,
            paths,
            progress: match task.progress.to_ascii_lowercase().as_str() {
                "claimed" => TaskProgress::Claimed,
                "submitted" => TaskProgress::Submitted,
                "approved" => TaskProgress::Approved,
                "completed" => TaskProgress::Completed,
                _ => TaskProgress::Pending,
            },
        });
    }
    if used
        && !input
            .declarations_notes
            .iter()
            .any(|note| note.kind == TicketFileNoteKind::CoverageUnknown && note.stage_number.is_none())
    {
        input
            .declarations_notes
            .push(limitation(TicketFileNoteKind::CoverageUnknown, None));
    }
}

fn chronology(ticket: &Ticket, evidence: &TicketFileEvidence, archived: bool, reopened: bool) -> Vec<(String, String)> {
    let observations = evidence
        .changes
        .iter()
        .map(|c| (c.stage_number, &c.execution_id, c.current_attempt))
        .chain(
            evidence
                .edges
                .iter()
                .map(|e| (e.stage_number, &e.execution_id, e.current_attempt)),
        );
    let attempts: BTreeSet<_> = observations
        .filter_map(|(stage, id, current)| Some((stage?, id.clone(), current)))
        .collect();
    let mut pairs = BTreeSet::new();
    for (stage, id, current) in &attempts {
        for (later_stage, later_id, later_current) in &attempts {
            if id == later_id {
                continue;
            }
            if stage == later_stage && !archived && !current && *later_current {
                pairs.insert((id.clone(), later_id.clone()));
            } else if stage < later_stage && !reopened {
                let earlier = ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number == *stage);
                let later = ticket
                    .entries
                    .iter()
                    .find(|entry| entry.stage_number == *later_stage);
                if earlier.is_some_and(|entry| {
                    entry.execution_id.is_some_and(|run| run.to_string() == *id)
                        && matches!(entry.status, EntryStatus::Finished { .. })
                        && entry.sequence_state.as_ref().is_some_and(|state| {
                            matches!(state.landing, StageLandingState::Landed { .. }) && !state.handoff_pending
                        })
                }) && later.is_some_and(|entry| {
                    entry
                        .execution_id
                        .is_some_and(|run| run.to_string() == *later_id)
                }) && !ticket
                    .entries
                    .iter()
                    .any(|entry| entry.reopen_reason.is_some())
                {
                    pairs.insert((id.clone(), later_id.clone()));
                }
            }
        }
    }
    let nodes: Vec<_> = pairs
        .iter()
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    for node in &nodes {
        let before: Vec<_> = pairs
            .iter()
            .filter(|(_, b)| b == node)
            .map(|(a, _)| a.clone())
            .collect();
        let after: Vec<_> = pairs
            .iter()
            .filter(|(a, _)| a == node)
            .map(|(_, b)| b.clone())
            .collect();
        for a in &before {
            for b in &after {
                if a != b {
                    pairs.insert((a.clone(), b.clone()));
                }
            }
        }
    }
    pairs.into_iter().collect()
}

/// A file's evidenced or declared state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum TicketFileState {
    Planned,
    InProgress,
    Completed,
}

/// A file and the tasks associated with its states.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketFileEntry {
    #[serde(default)]
    pub attribute_groups: Vec<String>,
    pub path: String,
    /// Distinct union of declaring tasks and both capture-edge sets.
    pub tasks: Vec<String>,
    /// Declaring tasks not yet started.
    pub planned_tasks: Vec<String>,
    pub in_progress_tasks: Vec<String>,
    pub completed_tasks: Vec<String>,
    pub planned: bool,
    pub in_progress: bool,
    pub completed: bool,
    /// An earlier state only when evidence proves it.
    pub earlier_state: Option<TicketFileState>,
    pub is_new: bool,
}

/// A limitation on the available file information.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum TicketFileNoteKind {
    EvidenceUnreadable,
    EvidenceCutShort,
    NoRecordedEvidence,
    CoverageUnknown,
    DeclarationsUnavailable,
    DeclaredPathsOmitted,
}

/// A counted limitation, optionally scoped to a stage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketFileNote {
    pub kind: TicketFileNoteKind,
    pub stage_number: Option<u32>,
    pub count: u32,
}

/// File information and its evidence limitations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketFilesAggregate {
    pub files: Vec<TicketFileEntry>,
    pub notes: Vec<TicketFileNote>,
}

/// Inputs whose chronology and timestamps have already been verified by their owners.
pub(super) struct FoldInput {
    pub(super) declarations: Vec<TaskFileDeclaration>,
    pub(super) omitted_paths: u32,
    pub(super) evidence: TicketFileEvidence,
    pub(super) unrecorded_stages: Vec<u32>,
    pub(super) declarations_notes: Vec<TicketFileNote>,
    pub(super) proven_before: Vec<(String, String)>,
}

#[derive(Default)]
struct FileFold {
    tasks: BTreeSet<String>,
    /// Declaring tasks by progress: pending, claimed or submitted, and approved or completed.
    planned: BTreeSet<String>,
    started: BTreeSet<String>,
    finished: BTreeSet<String>,
    /// Capturing tasks and observed states from evidence.
    in_progress_tasks: BTreeSet<String>,
    completed_tasks: BTreeSet<String>,
    in_progress: bool,
    completed: bool,
    is_new: bool,
    attempts: Vec<(String, ProjectFileState)>,
}

impl FileFold {
    fn observe(&mut self, execution_id: String, state: ProjectFileState) {
        match state {
            ProjectFileState::InProgress => self.in_progress = true,
            ProjectFileState::Completed => self.completed = true,
        }
        self.attempts.push((execution_id, state));
    }

    fn finish(self, path: String, chronology: &[(String, String)]) -> TicketFileEntry {
        let earlier_state = earlier_state(&self.attempts, chronology);
        let named = !(self.planned.is_empty() && self.started.is_empty() && self.finished.is_empty());
        let (planned, in_progress, completed) = if named {
            (
                !self.planned.is_empty(),
                !self.started.is_empty(),
                !self.finished.is_empty(),
            )
        } else {
            (false, self.in_progress, self.completed)
        };
        let (in_progress_tasks, completed_tasks) = if named {
            (self.started, self.finished)
        } else {
            (self.in_progress_tasks, self.completed_tasks)
        };
        TicketFileEntry {
            attribute_groups: Vec::new(),
            path,
            tasks: self.tasks.into_iter().collect(),
            planned,
            planned_tasks: self.planned.into_iter().collect(),
            in_progress_tasks: in_progress_tasks.into_iter().collect(),
            completed_tasks: completed_tasks.into_iter().collect(),
            in_progress,
            completed,
            earlier_state,
            is_new: self.is_new,
        }
    }
}

fn precedes(from: &str, to: &str, chronology: &[(String, String)]) -> bool {
    let mut pending = vec![from];
    let mut seen = HashSet::new();
    while let Some(current) = pending.pop() {
        if !seen.insert(current) {
            continue;
        }
        for (earlier, later) in chronology {
            if earlier == current {
                if later == to {
                    return true;
                }
                pending.push(later);
            }
        }
    }
    false
}

fn earlier_state(attempts: &[(String, ProjectFileState)], chronology: &[(String, String)]) -> Option<TicketFileState> {
    let mut result = None;
    for (first_id, first_state) in attempts {
        for (second_id, second_state) in attempts {
            if first_id == second_id || first_state == second_state || !precedes(first_id, second_id, chronology) {
                continue;
            }
            if precedes(second_id, first_id, chronology) {
                return None;
            }
            let state = match first_state {
                ProjectFileState::InProgress => TicketFileState::InProgress,
                ProjectFileState::Completed => TicketFileState::Completed,
            };
            if result.is_some_and(|previous| previous != state) {
                return None;
            }
            result = Some(state);
        }
    }
    result
}

fn note_kind(reason: ProjectFileNoteReason) -> TicketFileNoteKind {
    match reason {
        ProjectFileNoteReason::MissingObject
        | ProjectFileNoteReason::BaseUnresolved
        | ProjectFileNoteReason::RecordUnreadable
        | ProjectFileNoteReason::UnsupportedRoot
        | ProjectFileNoteReason::BrokenChain => TicketFileNoteKind::EvidenceUnreadable,
        ProjectFileNoteReason::AttemptBound
        | ProjectFileNoteReason::CommitBound
        | ProjectFileNoteReason::TreeBound
        | ProjectFileNoteReason::PathBound
        | ProjectFileNoteReason::TimeBound => TicketFileNoteKind::EvidenceCutShort,
        ProjectFileNoteReason::NoLocalRecord => TicketFileNoteKind::NoRecordedEvidence,
        ProjectFileNoteReason::UnboundRecord | ProjectFileNoteReason::AssociationAbsent => {
            TicketFileNoteKind::CoverageUnknown
        }
    }
}

/// Fold declarations and attributed or unattributed evidence without accessing storage.
///
/// A path named by tasks holds every state its tasks are in across the whole ticket; evidence sets the state
/// only of paths no task names.
pub(super) fn fold_ticket_files(input: FoldInput) -> TicketFilesAggregate {
    let mut files: BTreeMap<String, FileFold> = BTreeMap::new();
    for declaration in input.declarations {
        for path in declaration.paths {
            let file = files.entry(path).or_default();
            let tasks = match declaration.progress {
                TaskProgress::Pending => &mut file.planned,
                TaskProgress::Claimed | TaskProgress::Submitted => &mut file.started,
                TaskProgress::Approved | TaskProgress::Completed => &mut file.finished,
                TaskProgress::Cancelled => continue,
            };
            tasks.insert(declaration.task_id.clone());
            file.tasks.insert(declaration.task_id.clone());
        }
    }
    for change in input.evidence.changes {
        let file = files.entry(change.path).or_default();
        file.is_new |= change.added;
        file.observe(change.execution_id, change.state);
    }
    for edge in input.evidence.edges {
        let file = files.entry(edge.path).or_default();
        file.tasks.insert(edge.task_id.clone());
        match edge.state {
            ProjectFileState::InProgress => &mut file.in_progress_tasks,
            ProjectFileState::Completed => &mut file.completed_tasks,
        }
        .insert(edge.task_id);
        file.observe(edge.execution_id, edge.state);
    }
    let mut notes = input.declarations_notes;
    notes.extend(input.evidence.notes.into_iter().map(|note| TicketFileNote {
        kind: note_kind(note.reason),
        stage_number: note.stage_number,
        count: 1,
    }));
    notes.extend(
        input
            .unrecorded_stages
            .into_iter()
            .map(|stage_number| TicketFileNote {
                kind: TicketFileNoteKind::NoRecordedEvidence,
                stage_number: Some(stage_number),
                count: 1,
            }),
    );
    if input.omitted_paths > 0 {
        notes.push(TicketFileNote {
            kind: TicketFileNoteKind::DeclaredPathsOmitted,
            stage_number: None,
            count: input.omitted_paths,
        });
    }
    TicketFilesAggregate {
        files: files
            .into_iter()
            .map(|(path, file)| {
                let groups = input
                    .evidence
                    .attribute_groups
                    .get(&path)
                    .cloned()
                    .unwrap_or_default();
                let mut entry = file.finish(path, &input.proven_before);
                entry.attribute_groups = groups;
                entry
            })
            .collect(),
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn input() -> FoldInput {
        FoldInput {
            declarations: Vec::new(),
            omitted_paths: 0,
            evidence: TicketFileEvidence::default(),
            unrecorded_stages: Vec::new(),
            declarations_notes: Vec::new(),
            proven_before: Vec::new(),
        }
    }

    fn edge(task: &str, path: &str, at_ms: Option<i64>) -> Value {
        json!({"task_id": task, "path": path, "state": "Completed", "stage_number": null,
            "execution_id": task, "current_attempt": false, "at_ms": at_ms})
    }

    fn evidence(changes: Vec<Value>, edges: Vec<Value>, notes: Vec<Value>) -> TicketFileEvidence {
        serde_json::from_value(json!({"changes": changes, "edges": edges, "notes": notes})).unwrap()
    }

    fn declaration(task: &str, stage_number: u32, progress: TaskProgress) -> TaskFileDeclaration {
        TaskFileDeclaration {
            task_id: task.into(),
            stage_number,
            created_at_ms: 1,
            updated_at_ms: 10,
            paths: vec!["a".into()],
            progress,
        }
    }

    fn states(tasks: &[TaskProgress]) -> (bool, bool, bool) {
        let mut value = input();
        for (index, progress) in tasks.iter().enumerate() {
            value
                .declarations
                .push(declaration(&index.to_string(), index as u32 + 1, *progress));
        }
        // Evidence never moves a file its tasks name.
        let change = json!({"path": "a", "state": "Completed", "stage_number": 1,
            "execution_id": "run", "current_attempt": false, "added": false});
        value.evidence = evidence(vec![change], vec![], vec![]);
        let file = &fold_ticket_files(value).files[0];
        (file.planned, file.in_progress, file.completed)
    }

    #[test]
    fn a_named_file_holds_every_state_its_tasks_are_in() {
        use TaskProgress::{Approved, Claimed, Completed, Pending, Submitted};
        assert_eq!(states(&[Pending, Pending]), (true, false, false));
        for started in [Claimed, Submitted] {
            assert_eq!(states(&[Pending, started]), (true, true, false));
        }
        for finished in [Approved, Completed] {
            assert_eq!(states(&[Pending, finished]), (true, false, true));
            assert_eq!(states(&[finished, finished]), (false, false, true));
        }
        assert_eq!(states(&[Pending, Claimed, Approved]), (true, true, true));
    }

    #[test]
    fn task_lists_follow_progress_and_include_capturing_tasks() {
        let mut value = input();
        value
            .declarations
            .push(declaration("done", 1, TaskProgress::Completed));
        value
            .declarations
            .push(declaration("next", 2, TaskProgress::Pending));
        value.evidence = evidence(vec![], vec![edge("other", "a", Some(11))], vec![]);
        let file = &fold_ticket_files(value).files[0];
        assert_eq!(file.planned_tasks, ["next"]);
        assert_eq!(file.completed_tasks, ["done"]);
        assert_eq!(file.tasks, ["done", "next", "other"]);
    }

    #[test]
    fn chronology_and_unattributed_changes_preserve_evidence() {
        let mut value = input();
        let changes = [
            ("old", ProjectFileState::Completed, true),
            ("new", ProjectFileState::InProgress, false),
        ]
        .into_iter()
        .map(|(id, state, added)| {
            json!({
                "path": "file", "state": state, "stage_number": null,
                "execution_id": id, "current_attempt": false, "added": added
            })
        })
        .collect();
        value.proven_before = vec![("old".into(), "middle".into()), ("middle".into(), "new".into())];
        value.evidence = evidence(changes, vec![], vec![json!({"reason": "TreeBound", "stage_number": 2})]);
        value.omitted_paths = 3;
        let result = fold_ticket_files(value);
        let file = &result.files[0];
        assert!(file.tasks.is_empty() && file.completed && file.in_progress && file.is_new);
        assert_eq!(file.earlier_state, Some(TicketFileState::Completed));
        assert_eq!(result.notes[0].kind, TicketFileNoteKind::EvidenceCutShort);
        assert_eq!(result.notes[1].count, 3);
    }

    #[test]
    fn contradictory_chronology_is_not_an_earlier_state() {
        let attempts = vec![
            ("a".into(), ProjectFileState::Completed),
            ("b".into(), ProjectFileState::InProgress),
        ];
        assert_eq!(earlier_state(&attempts, &[]), None);
        assert_eq!(
            earlier_state(&attempts, &[("a".into(), "b".into()), ("b".into(), "a".into())]),
            None
        );
    }
}
