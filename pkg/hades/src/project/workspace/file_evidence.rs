use std::collections::{HashMap, VecDeque};
use std::ops::ControlFlow;
use std::path::Path;
use std::time::{Duration, Instant};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use gix::bstr::BStr;
use gix::diff::tree::{self, Visit, visit};
use gix::object::tree::EntryKind;

use super::WorkspaceError;
use super::git_link::phase_branch_tip;
use super::git_reads::supported_evidence_root;
use super::record::LandingCapture;
use super::task_capture::{CaptureRow, decode_capture_description, read_close, read_head};
use super::{JobRecordStore, RootAssemblyRecord, RootStore, WorkspaceIntent, YachWorkspaceHook, hook_landing, jj};
use crate::project::types::{
    FileEvidenceAttempt, ProjectFileChange, ProjectFileNote, ProjectFileNoteReason, ProjectFileState,
    ProjectLandingState, ProjectTaskEdge, TicketFileEvidence,
};
use crate::utils::database::open_local_db;

const ACCEPTED_LANDINGS: &str = include_str!("queries/ticket_accepted_landings.sql");
const TICKET_PROJECT: &str = include_str!("../queries/change_publish_ticket_project.sql");
const STAGE_EXECUTION: &str = include_str!("queries/task_capture_stage_execution.sql");
const ASSOCIATION: &str = include_str!("queries/task_capture_association_read.sql");
const CHECKPOINT: &str = include_str!("queries/load_workspace_checkpoint.sql");
const CAPTURES: &str = include_str!("queries/file_evidence_capture_list.sql");

fn note(output: &mut TicketFileEvidence, reason: ProjectFileNoteReason, stage: Option<u32>) {
    output.notes.push(ProjectFileNote {
        reason,
        stage_number: stage,
    });
}

pub(super) struct ReadContext<'a> {
    pub(super) repo: &'a gix::Repository,
    pub(super) root: &'a Path,
    pub(super) directory: &'a Path,
    pub(super) project: &'a str,
    pub(super) ticket: &'a str,
}

/// Reads bound execution trees, including the working copy of a local running attempt.
pub(in crate::project) async fn read_ticket_file_evidence(
    project_root: &Path,
    config_dir: &Path,
    project_id: &str,
    ticket_id: &str,
    attempts: Vec<FileEvidenceAttempt>,
    declared_paths: Vec<String>,
) -> TicketFileEvidence {
    let root = project_root.to_path_buf();
    let directory = config_dir.to_path_buf();
    let project = project_id.to_owned();
    let ticket = ticket_id.to_owned();
    let started = Instant::now();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut output = TicketFileEvidence::default();
        let mut budget = ReadBudget::new(started);
        let Some(repo) = supported_evidence_root(&root, budget.deadline)
            .then(|| gix::open::Options::isolated().open(&root).ok())
            .flatten()
        else {
            let reason = if Instant::now() >= budget.deadline {
                ProjectFileNoteReason::TimeBound
            } else {
                ProjectFileNoteReason::UnsupportedRoot
            };
            note(&mut output, reason, None);
            return output;
        };
        let context = ReadContext {
            repo: &repo,
            root: &root,
            directory: &directory,
            project: &project,
            ticket: &ticket,
        };
        runtime.block_on(read_evidence(&context, attempts, &mut budget, &mut output));
        if let Ok(index) = repo.index_or_empty()
            && let Ok(mut stack) =
                repo.attributes_only(&index, gix::worktree::stack::state::attributes::Source::IdMapping)
        {
            let paths: std::collections::BTreeSet<_> = declared_paths
                .into_iter()
                .chain(output.changes.iter().map(|c| c.path.clone()))
                .chain(output.edges.iter().map(|e| e.path.clone()))
                .collect();
            let mut matches = stack.attribute_matches();
            for path in paths {
                if let Ok(entry) = stack.at_path(&path, None)
                    && entry.matching_attributes(&mut matches)
                {
                    let mut groups = Vec::new();
                    for attr in matches.iter() {
                        let a = attr.assignment;
                        let enabled = match a.state {
                            gix::attrs::StateRef::Set => true,
                            gix::attrs::StateRef::Value(v) => v.as_bstr() == "true",
                            _ => false,
                        };
                        if !enabled {
                            continue;
                        }
                        let group = match a.name.as_str() {
                            "linguist-generated" => "Generated",
                            "linguist-documentation" => "Documentation",
                            "linguist-vendored" => "Vendored",
                            _ => continue,
                        };
                        groups.push(group.to_owned());
                    }
                    if !groups.is_empty() {
                        output.attribute_groups.insert(path, groups);
                    }
                }
            }
        }
        output
    })
    .await
    .unwrap_or_else(|_| {
        let mut output = TicketFileEvidence::default();
        note(&mut output, ProjectFileNoteReason::RecordUnreadable, None);
        output
    })
}

async fn read_evidence(
    context: &ReadContext<'_>,
    attempts: Vec<FileEvidenceAttempt>,
    budget: &mut ReadBudget,
    output: &mut TicketFileEvidence,
) {
    let ReadContext {
        directory,
        project,
        ticket,
        ..
    } = *context;
    let Ok(db) = open_local_db(directory).await else {
        note(output, ProjectFileNoteReason::RecordUnreadable, None);
        return;
    };
    let Ok(connection) = connect_database(&db).await else {
        note(output, ProjectFileNoteReason::RecordUnreadable, None);
        return;
    };
    let mut candidates: Vec<(FileEvidenceAttempt, bool)> = attempts.into_iter().map(|a| (a, true)).collect();
    let maximum = budget.candidates_left as usize;
    if candidates.len() > maximum {
        candidates.truncate(maximum);
        note(output, ProjectFileNoteReason::AttemptBound, None);
    } else {
        let (mut cursor_stage, mut cursor_execution) = (-1_i64, String::new());
        'pages: loop {
            if Instant::now() >= budget.deadline {
                note(output, ProjectFileNoteReason::TimeBound, None);
                break;
            }
            let Ok(mut rows) = connection
                .query(
                    ACCEPTED_LANDINGS,
                    (project, ticket, cursor_stage, cursor_execution.as_str(), 33_i64),
                )
                .await
            else {
                note(output, ProjectFileNoteReason::RecordUnreadable, None);
                break;
            };
            let mut page = Vec::new();
            loop {
                if Instant::now() >= budget.deadline {
                    note(output, ProjectFileNoteReason::TimeBound, None);
                    break 'pages;
                }
                match rows.next().await {
                    Ok(Some(row)) => {
                        let (Ok(stage), Ok(flow), Ok(execution)) =
                            (row.get::<i64>(0), row.get::<String>(1), row.get::<String>(2))
                        else {
                            note(output, ProjectFileNoteReason::RecordUnreadable, None);
                            break 'pages;
                        };
                        page.push((stage, flow, execution));
                    }
                    Ok(None) => break,
                    Err(_) => {
                        note(output, ProjectFileNoteReason::RecordUnreadable, None);
                        break 'pages;
                    }
                }
            }
            let more = page.len() > 32;
            for (stage, flow, execution) in page.into_iter().take(32) {
                cursor_stage = stage;
                cursor_execution = execution.clone();
                let Ok(stage_number) = u32::try_from(stage) else {
                    note(output, ProjectFileNoteReason::RecordUnreadable, None);
                    continue;
                };
                if !candidates.iter().any(|(a, _)| a.execution_id == execution) {
                    if candidates.len() == maximum {
                        note(output, ProjectFileNoteReason::AttemptBound, None);
                        break 'pages;
                    }
                    candidates.push((
                        FileEvidenceAttempt {
                            stage_number,
                            flow_id: flow,
                            execution_id: execution,
                        },
                        false,
                    ));
                }
            }
            if !more {
                break;
            }
        }
    }
    for (attempt, current) in candidates {
        if Instant::now() >= budget.deadline {
            note(output, ProjectFileNoteReason::TimeBound, Some(attempt.stage_number));
            break;
        }
        if budget.candidates_left == 0 {
            note(output, ProjectFileNoteReason::AttemptBound, None);
            break;
        }
        budget.candidates_left -= 1;
        if bind_and_resolve_attempt(context, &connection, &attempt, current, budget, output).await {
            break;
        }
    }
}

async fn bind_and_resolve_attempt(
    context: &ReadContext<'_>,
    connection: &turso::Connection,
    attempt: &FileEvidenceAttempt,
    current: bool,
    budget: &mut ReadBudget,
    output: &mut TicketFileEvidence,
) -> bool {
    let Some(binding) = bind_attempt(context, connection, attempt, current, output).await else {
        return false;
    };
    let tip = match binding.preview_tree().await {
        Ok(tree) => tree,
        Err(_) => {
            note(
                output,
                ProjectFileNoteReason::RecordUnreadable,
                Some(attempt.stage_number),
            );
            binding.tip
        }
    };
    let BoundAttempt { base, state, head, .. } = binding;
    match whole_attempt_changes(context, (base, tip), state, attempt, current, budget, output) {
        Ok(false) => {}
        Ok(true) => return true,
        Err(()) => return false,
    }
    read_capture_chain(
        context,
        connection,
        attempt,
        current,
        budget,
        output,
        (base, state, head),
    )
    .await
}

/// Recorded pair after validating the attempt and its association.
pub(super) struct BoundAttempt {
    pub(super) base: gix::ObjectId,
    pub(super) tip: gix::ObjectId,
    pub(super) state: ProjectFileState,
    pub(super) head: Option<String>,
    pub(super) workspace: Option<RootAssemblyRecord>,
}

impl BoundAttempt {
    /// Never derive a filesystem path from a requested file or from the caller's execution ID.
    pub(super) async fn preview_tree(&self) -> Result<gix::ObjectId, WorkspaceError> {
        let Some(root) = &self.workspace else {
            return Ok(self.tip);
        };
        let parent = root
            .managed_parent
            .as_deref()
            .ok_or(WorkspaceError::JobRecordPathInvalid)?;
        let path = YachWorkspaceHook::managed_root(
            parent,
            root.execution_id,
            &root.mount_point,
            Some(&root.project_root),
            false,
        )?;
        if !path.is_dir() {
            return Ok(self.tip);
        }
        match path.join(".jj").symlink_metadata() {
            Ok(meta) if meta.is_dir() => jj::live_tree(&path).await,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => hook_landing::live_git_tree(root),
            _ => Err(WorkspaceError::JobRecordPathInvalid),
        }
    }
}

async fn bind_identity(
    context: &ReadContext<'_>,
    connection: &turso::Connection,
    attempt: &FileEvidenceAttempt,
    current: bool,
    output: &mut TicketFileEvidence,
) -> Option<(ProjectLandingState, Option<RootAssemblyRecord>, Option<String>)> {
    let ReadContext {
        root,
        directory,
        project,
        ticket,
        ..
    } = *context;
    let stage = Some(attempt.stage_number);
    let (Ok(flow), Ok(execution)) = (
        uuid::Uuid::parse_str(&attempt.flow_id),
        uuid::Uuid::parse_str(&attempt.execution_id),
    ) else {
        note(output, ProjectFileNoteReason::UnboundRecord, stage);
        return None;
    };
    let flow = FlowId(flow);
    let execution = FlowExecutionId(execution);
    let landing = match JobRecordStore::new(directory)
        .read_landing(flow, execution)
        .await
    {
        Ok(value) => value,
        Err(_) => {
            note(output, ProjectFileNoteReason::RecordUnreadable, stage);
            return None;
        }
    };
    let frozen = super::landing::frozen_record(directory, flow, execution)
        .await
        .ok();
    let record = frozen.as_ref().and_then(|f| f.record.as_ref());
    let captured = frozen.as_ref().and_then(|f| f.capture.as_ref());
    let mut bound = false;
    if let Some(capture) = captured {
        match capture {
            LandingCapture::Captured {
                project_id: Some(p),
                ticket_id: Some(t),
                stage_number: Some(s),
                ..
            } => {
                if p != project || t != ticket || *s != attempt.stage_number {
                    note(output, ProjectFileNoteReason::UnboundRecord, stage);
                    return None;
                }
                bound = true;
            }
            _ => {
                note(output, ProjectFileNoteReason::AssociationAbsent, stage);
                return None;
            }
        }
    }
    if current {
        let ticket_project = async {
            let mut rows = connection.query(TICKET_PROJECT, (ticket,)).await.ok()?;
            rows.next().await.ok()??.get::<String>(0).ok()
        }
        .await;
        let tuple = async {
            let mut rows = connection
                .query(STAGE_EXECUTION, (ticket, i64::from(attempt.stage_number)))
                .await
                .ok()?;
            let row = rows.next().await.ok()??;
            Some((row.get::<Option<String>>(0).ok()?, row.get::<Option<String>>(1).ok()?))
        }
        .await;
        if ticket_project.as_deref() != Some(project)
            || tuple != Some((Some(attempt.flow_id.clone()), Some(attempt.execution_id.clone())))
        {
            note(output, ProjectFileNoteReason::UnboundRecord, stage);
            return None;
        }
        bound = true;
    }
    if !bound {
        note(output, ProjectFileNoteReason::AssociationAbsent, stage);
        return None;
    }
    let intent = WorkspaceIntent::load(directory, flow).await.ok().flatten();
    if intent
        .as_ref()
        .and_then(|i| i.project_id.as_ref())
        .is_some_and(|id| id.0 != project)
        || (current
            && intent.as_ref().is_none_or(|i| {
                i.project_id.as_ref().is_none_or(|id| id.0 != project)
                    || i.owner.as_ref().is_none_or(|owner| {
                        owner.kind != super::WorkspaceOwnerKind::TicketStage || owner.reference != attempt.flow_id
                    })
            }))
    {
        note(output, ProjectFileNoteReason::UnboundRecord, stage);
        return None;
    }
    let local_root = match RootStore::new(directory)
        .load_execution(flow, execution)
        .await
    {
        Ok(root) => root,
        Err(_) => {
            note(output, ProjectFileNoteReason::UnboundRecord, stage);
            return None;
        }
    };
    if local_root.as_ref().is_some_and(|r| r.project_root != root)
        || record.is_some_and(|r| {
            r.flow_id != flow
                || r.execution_id != execution
                || r.root.flow_id != flow
                || r.root.execution_id != execution
                || Some(&r.capture) != captured
        })
    {
        note(output, ProjectFileNoteReason::UnboundRecord, stage);
        return None;
    }
    Some((landing, local_root, record.map(|record| record.root.commit_id.clone())))
}

/// Bind an attempt to its durable base and landing or checkpoint.
pub(super) async fn bind_attempt(
    context: &ReadContext<'_>,
    connection: &turso::Connection,
    attempt: &FileEvidenceAttempt,
    current: bool,
    output: &mut TicketFileEvidence,
) -> Option<BoundAttempt> {
    let (landing, local_root, recorded_base) = bind_identity(context, connection, attempt, current, output).await?;
    let local_base = local_root.as_ref().map(|root| root.commit_id.clone());
    let phase_tip = local_root
        .as_ref()
        .and_then(|root| root.phase_branch.as_deref())
        .and_then(|branch| phase_branch_tip(context.repo, branch));
    let ticket = context.ticket;
    let stage = Some(attempt.stage_number);
    let (state, tip) = match landing {
        ProjectLandingState::Landed { landing } => match landing.work {
            Some(work) => (ProjectFileState::Completed, work.state),
            None => return None,
        },
        _ => {
            let checkpoint: Result<Option<String>, turso::Error> = async {
                let mut rows = connection
                    .query(CHECKPOINT, (attempt.execution_id.as_str(),))
                    .await?;
                rows.next()
                    .await?
                    .map(|row| row.get::<String>(1))
                    .transpose()
            }
            .await;
            match (checkpoint, phase_tip) {
                (Ok(Some(tip)), _) => (ProjectFileState::InProgress, tip),
                (Ok(None), Some(tip)) => (ProjectFileState::InProgress, tip.to_string()),
                (Ok(None), None) if local_base.is_some() => (ProjectFileState::InProgress, local_base.clone()?),
                (Ok(None), None) => {
                    note(output, ProjectFileNoteReason::NoLocalRecord, stage);
                    return None;
                }
                (Err(_), _) => {
                    note(output, ProjectFileNoteReason::RecordUnreadable, stage);
                    return None;
                }
            }
        }
    };
    let association = async {
        let mut rows = connection
            .query(ASSOCIATION, (ticket, i64::from(attempt.stage_number)))
            .await
            .ok()?;
        let row = rows.next().await.ok()??;
        Some((
            row.get::<String>(0).ok()?,
            row.get::<String>(1).ok()?,
            row.get::<Option<String>>(2).ok()?,
            row.get::<String>(3).ok()?,
        ))
    }
    .await;
    if association.as_ref().is_some_and(|(e, landed, _, _)| {
        e == &attempt.execution_id && state == ProjectFileState::Completed && landed != &tip
    }) {
        note(output, ProjectFileNoteReason::UnboundRecord, stage);
        return None;
    }
    let associated = association.filter(|(e, _, _, _)| e == &attempt.execution_id);
    let base = associated
        .as_ref()
        .map(|a| a.3.clone())
        .or(local_base)
        .or(recorded_base);
    let Some(base) = base else {
        note(output, ProjectFileNoteReason::BaseUnresolved, stage);
        return None;
    };
    let (Ok(base_id), Ok(mut tip_id)) = (
        gix::ObjectId::from_hex(base.as_bytes()),
        gix::ObjectId::from_hex(tip.as_bytes()),
    ) else {
        note(output, ProjectFileNoteReason::BaseUnresolved, stage);
        return None;
    };
    // Checkpoints only follow node transitions; a Git-first stage's own commits move its phase branch in between.
    if state == ProjectFileState::InProgress
        && let Some(branch) = phase_tip
        && branch != base_id
        && (tip_id == base_id || commit_seconds(context.repo, branch) > commit_seconds(context.repo, tip_id))
    {
        tip_id = branch;
    }
    let head = associated.as_ref().and_then(|a| a.2.clone());
    Some(BoundAttempt {
        base: base_id,
        tip: tip_id,
        state,
        head,
        workspace: local_root
            .filter(|root| current && state == ProjectFileState::InProgress && root.managed_parent.is_some()),
    })
}

fn commit_seconds(repo: &gix::Repository, id: gix::ObjectId) -> Option<i64> {
    Some(repo.find_commit(id).ok()?.time().ok()?.seconds)
}

async fn read_capture_chain(
    context: &ReadContext<'_>,
    connection: &turso::Connection,
    attempt: &FileEvidenceAttempt,
    current: bool,
    budget: &mut ReadBudget,
    output: &mut TicketFileEvidence,
    (base_id, state, head): (gix::ObjectId, ProjectFileState, Option<String>),
) -> bool {
    let repo = context.repo;
    let ticket = context.ticket;
    let stage = Some(attempt.stage_number);
    let captures = async {
        let mut rows = connection
            .query(
                CAPTURES,
                (attempt.execution_id.as_str(), i64::from(budget.chain_commits_left) + 1),
            )
            .await
            .ok()?;
        let mut captures = Vec::new();
        while let Some(row) = rows.next().await.ok()? {
            if Instant::now() >= budget.deadline {
                return None;
            }
            captures.push(CaptureRow {
                task_id: row.get(0).ok()?,
                ticket_id: row.get(1).ok()?,
                stage_number: row.get(2).ok()?,
                capture_index: row.get(3).ok()?,
                commit_id: row.get(4).ok()?,
                created_at: row.get(5).ok()?,
            });
        }
        Some(captures)
    }
    .await;
    let Some(captures) = captures else {
        note(
            output,
            if Instant::now() >= budget.deadline {
                ProjectFileNoteReason::TimeBound
            } else {
                ProjectFileNoteReason::RecordUnreadable
            },
            stage,
        );
        return Instant::now() >= budget.deadline;
    };
    if captures
        .iter()
        .any(|r| r.ticket_id != ticket || r.stage_number != i64::from(attempt.stage_number) || r.task_id.is_empty())
    {
        note(output, ProjectFileNoteReason::UnboundRecord, stage);
        return false;
    }
    let head = match head {
        Some(head) => Some(head),
        None => read_close(connection, &attempt.execution_id)
            .await
            .ok()
            .flatten()
            .flatten()
            .or(read_head(connection, &attempt.execution_id)
                .await
                .ok()
                .flatten()),
    };
    let mut chain = Vec::new();
    let mut previous = base_id;
    for row in &captures {
        if budget.chain_commits_left == 0 {
            note(output, ProjectFileNoteReason::CommitBound, stage);
            return true;
        }
        if Instant::now() >= budget.deadline {
            note(output, ProjectFileNoteReason::TimeBound, stage);
            return true;
        }
        budget.chain_commits_left -= 1;
        let Ok(id) = gix::ObjectId::from_hex(row.commit_id.as_bytes()) else {
            note(output, ProjectFileNoteReason::UnboundRecord, stage);
            return false;
        };
        let Ok(commit) = repo.find_commit(id) else {
            note(output, ProjectFileNoteReason::MissingObject, stage);
            return false;
        };
        let parents: Vec<_> = commit.parent_ids().map(|p| p.detach()).collect();
        if parents != [previous] {
            note(output, ProjectFileNoteReason::BrokenChain, stage);
            return false;
        }
        let identity = commit.message_raw().ok().and_then(|m| {
            std::str::from_utf8(m.as_ref())
                .ok()
                .and_then(decode_capture_description)
        });
        if !identity.as_ref().is_some_and(|v| {
            v.ticket_id == ticket && v.stage_number == attempt.stage_number && v.task_id.0.to_string() == row.task_id
        }) {
            note(output, ProjectFileNoteReason::UnboundRecord, stage);
            return false;
        }
        chain.push((previous, id, row.task_id.clone()));
        previous = id;
    }
    if let Some(head) = head.filter(|head| head != &previous.to_string()) {
        let Ok(mut cursor) = gix::ObjectId::from_hex(head.as_bytes()) else {
            note(output, ProjectFileNoteReason::UnboundRecord, stage);
            return false;
        };
        let mut recovered = Vec::new();
        while cursor != previous {
            if budget.chain_commits_left == 0 {
                note(output, ProjectFileNoteReason::CommitBound, stage);
                return true;
            }
            if Instant::now() >= budget.deadline {
                note(output, ProjectFileNoteReason::TimeBound, stage);
                return true;
            }
            budget.chain_commits_left -= 1;
            let Ok(commit) = repo.find_commit(cursor) else {
                note(output, ProjectFileNoteReason::MissingObject, stage);
                return false;
            };
            let parents: Vec<_> = commit.parent_ids().map(|p| p.detach()).collect();
            if parents.len() != 1 {
                note(output, ProjectFileNoteReason::BrokenChain, stage);
                return false;
            }
            let identity = commit.message_raw().ok().and_then(|m| {
                std::str::from_utf8(m.as_ref())
                    .ok()
                    .and_then(decode_capture_description)
            });
            let Some(task) = identity
                .as_ref()
                .filter(|v| v.ticket_id == ticket && v.stage_number == attempt.stage_number)
                .map(|v| v.task_id.0.to_string())
            else {
                note(output, ProjectFileNoteReason::UnboundRecord, stage);
                return false;
            };
            recovered.push((parents[0], cursor, task));
            cursor = parents[0];
        }
        recovered.reverse();
        chain.extend(recovered);
    }
    emit_changes(context, attempt, current, budget, output, state, chain)
}

fn emit_changes(
    context: &ReadContext<'_>,
    attempt: &FileEvidenceAttempt,
    current: bool,
    budget: &mut ReadBudget,
    output: &mut TicketFileEvidence,
    state: ProjectFileState,
    chain: Vec<(gix::ObjectId, gix::ObjectId, String)>,
) -> bool {
    let stage = Some(attempt.stage_number);
    let compare = |from, to, budget: &mut ReadBudget, output: &mut TicketFileEvidence| -> Option<TreeComparison> {
        match compare_trees(context.repo, from, to, budget) {
            Ok(result) => Some(result),
            Err(_) => {
                note(output, ProjectFileNoteReason::MissingObject, stage);
                None
            }
        }
    };
    for (from, to, task) in chain {
        let Some(result) = compare(from, to, budget, output) else {
            return false;
        };
        for change in result.changes {
            for path in change
                .renamed_from
                .into_iter()
                .chain(std::iter::once(change.path))
            {
                output.edges.push(ProjectTaskEdge {
                    task_id: task.clone(),
                    path,
                    state,
                    stage_number: stage,
                    execution_id: attempt.execution_id.clone(),
                    current_attempt: current,
                    at_ms: None,
                });
            }
        }
        if let Some(stop) = result.stopped {
            note(output, stop_reason(stop), stage);
            return true;
        }
    }
    false
}

fn whole_attempt_changes(
    context: &ReadContext<'_>,
    (base, tip): (gix::ObjectId, gix::ObjectId),
    state: ProjectFileState,
    attempt: &FileEvidenceAttempt,
    current: bool,
    budget: &mut ReadBudget,
    output: &mut TicketFileEvidence,
) -> Result<bool, ()> {
    if base == tip {
        return Ok(false);
    }
    let stage = Some(attempt.stage_number);
    let result = match compare_trees(context.repo, base, tip, budget) {
        Ok(result) => result,
        Err(_) => {
            note(output, ProjectFileNoteReason::MissingObject, stage);
            return Err(());
        }
    };
    for change in result.changes {
        let added = result.stopped.is_none() && change.kind == PathChangeKind::Added;
        if let Some(source) = change.renamed_from {
            output.changes.push(ProjectFileChange {
                path: source,
                state,
                stage_number: stage,
                execution_id: attempt.execution_id.clone(),
                current_attempt: current,
                added: false,
            });
        }
        output.changes.push(ProjectFileChange {
            path: change.path,
            state,
            stage_number: stage,
            execution_id: attempt.execution_id.clone(),
            current_attempt: current,
            added,
        });
    }
    if let Some(stop) = result.stopped {
        note(output, stop_reason(stop), stage);
        return Ok(true);
    }
    Ok(false)
}

fn stop_reason(stop: DiffStop) -> ProjectFileNoteReason {
    match stop {
        DiffStop::Path => ProjectFileNoteReason::PathBound,
        DiffStop::Tree => ProjectFileNoteReason::TreeBound,
        DiffStop::Time => ProjectFileNoteReason::TimeBound,
    }
}

/// A changed path, classified from the two recorded trees.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PathChangeKind {
    Added,
    Deleted,
    Modified,
    Renamed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PathChange {
    pub(super) path: String,
    pub(super) kind: PathChangeKind,
    pub(super) renamed_from: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DiffStop {
    Path,
    Tree,
    Time,
}

/// Shared read limits, enforced at each visit before subtree descent.
/// The deadline is cooperative: a single blocking object read cannot be preempted.
pub(super) struct ReadBudget {
    pub(super) deadline: Instant,
    pub(super) tree_entries_left: u32,
    pub(super) paths_left: u32,
    pub(super) chain_commits_left: u32,
    pub(super) candidates_left: u32,
}

impl ReadBudget {
    pub(super) fn new(started: Instant) -> Self {
        Self {
            deadline: started + Duration::from_secs(8),
            tree_entries_left: 100_000,
            paths_left: 20_000,
            chain_commits_left: 512,
            candidates_left: 128,
        }
    }
}

pub(super) struct TreeComparison {
    pub(super) changes: Vec<PathChange>,
    pub(super) stopped: Option<DiffStop>,
}

struct RecordedChange {
    change: PathChange,
    identity: Option<(gix::ObjectId, EntryKind)>,
}

struct DiffVisitor<'a> {
    recorder: tree::Recorder,
    budget: &'a mut ReadBudget,
    changes: Vec<RecordedChange>,
    stopped: Option<DiffStop>,
    invalid_path: bool,
}

impl DiffVisitor<'_> {
    fn count_entry(&mut self) {
        if self.stopped.is_some() {
            return;
        }
        if Instant::now() >= self.budget.deadline {
            self.stopped = Some(DiffStop::Time);
        } else if self.budget.tree_entries_left == 0 {
            self.stopped = Some(DiffStop::Tree);
        } else {
            self.budget.tree_entries_left -= 1;
        }
    }
}

impl Visit for DiffVisitor<'_> {
    fn pop_front_tracked_path_and_set_current(&mut self) {
        self.recorder.pop_front_tracked_path_and_set_current();
    }

    fn push_back_tracked_path_component(&mut self, component: &BStr) {
        self.count_entry();
        self.recorder.push_back_tracked_path_component(component);
    }

    fn push_path_component(&mut self, component: &BStr) {
        self.count_entry();
        self.recorder.push_path_component(component);
    }

    fn pop_path_component(&mut self) {
        self.recorder.pop_path_component();
    }

    fn visit(&mut self, change: visit::Change) -> visit::Action {
        self.count_entry();
        if self.stopped.is_some() {
            return ControlFlow::Break(());
        }
        if !matches!(
            change.entry_mode().kind(),
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link
        ) {
            return ControlFlow::Continue(());
        }
        if self.changes.len() >= 4_000 || self.budget.paths_left == 0 {
            self.stopped = Some(DiffStop::Path);
            return ControlFlow::Break(());
        }
        let Ok(path) = std::str::from_utf8(self.recorder.path().as_ref()) else {
            self.invalid_path = true;
            return ControlFlow::Break(());
        };
        let (kind, identity) = match change {
            visit::Change::Addition { entry_mode, oid, .. } => (PathChangeKind::Added, Some((oid, entry_mode.kind()))),
            visit::Change::Deletion { entry_mode, oid, .. } => {
                (PathChangeKind::Deleted, Some((oid, entry_mode.kind())))
            }
            visit::Change::Modification { .. } => (PathChangeKind::Modified, None),
        };
        self.changes.push(RecordedChange {
            change: PathChange {
                path: path.to_owned(),
                kind,
                renamed_from: None,
            },
            identity,
        });
        self.budget.paths_left -= 1;
        ControlFlow::Continue(())
    }
}

/// Compare recorded commits without reading blob data or accessing a working copy.
pub(super) fn compare_trees(
    repo: &gix::Repository,
    base: gix::ObjectId,
    tip: gix::ObjectId,
    budget: &mut ReadBudget,
) -> Result<TreeComparison, WorkspaceError> {
    if Instant::now() >= budget.deadline {
        return Ok(TreeComparison {
            changes: Vec::new(),
            stopped: Some(DiffStop::Time),
        });
    }
    let base = repo
        .find_commit(base)
        .map_err(|e| WorkspaceError::Jj(Box::new(e)))?
        .tree()
        .map_err(|e| WorkspaceError::Jj(Box::new(e)))?;
    let tip = repo
        .find_object(tip)
        .map_err(|e| WorkspaceError::Jj(Box::new(e)))?
        .peel_to_tree()
        .map_err(|e| WorkspaceError::Jj(Box::new(e)))?;
    let mut visitor = DiffVisitor {
        recorder: tree::Recorder::default(),
        budget,
        changes: Vec::new(),
        stopped: None,
        invalid_path: false,
    };
    let result = gix::diff::tree(
        gix::objs::TreeRefIter::from_bytes(&base.data, base.id.kind()),
        gix::objs::TreeRefIter::from_bytes(&tip.data, tip.id.kind()),
        tree::State::default(),
        &repo.objects,
        &mut visitor,
    );
    if visitor.invalid_path {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    if let Err(error) = result
        && visitor.stopped.is_none()
    {
        return Err(WorkspaceError::Jj(Box::new(error)));
    }
    if visitor.stopped.is_none() && Instant::now() >= visitor.budget.deadline {
        visitor.stopped = Some(DiffStop::Time);
    }
    visitor
        .changes
        .sort_by(|a, b| a.change.path.cmp(&b.change.path));
    let mut deleted: HashMap<(gix::ObjectId, EntryKind), VecDeque<usize>> = HashMap::new();
    for (index, item) in visitor.changes.iter().enumerate() {
        if item.change.kind == PathChangeKind::Deleted
            && let Some(identity) = item.identity
        {
            deleted.entry(identity).or_default().push_back(index);
        }
    }
    let mut paired = vec![false; visitor.changes.len()];
    for index in 0..visitor.changes.len() {
        if visitor.changes[index].change.kind != PathChangeKind::Added {
            continue;
        }
        if let Some(source) = visitor.changes[index]
            .identity
            .and_then(|identity| deleted.get_mut(&identity))
            .and_then(VecDeque::pop_front)
        {
            let from = visitor.changes[source].change.path.clone();
            paired[source] = true;
            visitor.changes[index].change.kind = PathChangeKind::Renamed;
            visitor.changes[index].change.renamed_from = Some(from);
        }
    }
    Ok(TreeComparison {
        changes: visitor
            .changes
            .into_iter()
            .zip(paired)
            .filter_map(|(item, paired)| (!paired).then_some(item.change))
            .collect(),
        stopped: visitor.stopped,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gix::object::tree::EntryKind;

    use super::{DiffStop, PathChangeKind, ReadBudget, ReadContext, compare_trees, whole_attempt_changes};
    use crate::project::types::{FileEvidenceAttempt, ProjectFileState, TicketFileEvidence};

    #[test]
    fn object_store_inspection_respects_expired_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let _repo = gix::init(dir.path()).unwrap();
        assert!(!super::supported_evidence_root(
            dir.path(),
            Instant::now() - Duration::from_secs(1)
        ));
    }

    fn commit(repo: &gix::Repository, tree: gix::ObjectId, name: &str) -> gix::ObjectId {
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        repo.commit_as(
            signature,
            signature,
            name,
            "fixture",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach()
    }

    #[test]
    fn identical_rename_is_one_record() {
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init_bare(dir.path()).unwrap();
        let blob = repo.write_blob(b"same").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("old", EntryKind::Blob, blob).unwrap();
        let base = commit(&repo, tree.write().unwrap().detach(), "refs/heads/base");
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("new", EntryKind::Blob, blob).unwrap();
        let tip = commit(&repo, tree.write().unwrap().detach(), "refs/heads/tip");
        let comparison = compare_trees(&repo, base, tip, &mut ReadBudget::new(Instant::now())).unwrap();
        assert_eq!(comparison.stopped, None);
        assert_eq!(comparison.changes.len(), 1);
        assert_eq!(comparison.changes[0].kind, PathChangeKind::Renamed);
        assert_eq!(comparison.changes[0].path, "new");
        assert_eq!(comparison.changes[0].renamed_from.as_deref(), Some("old"));

        let attempt = FileEvidenceAttempt {
            stage_number: 1,
            flow_id: "flow".into(),
            execution_id: "run".into(),
        };
        let mut evidence = TicketFileEvidence::default();
        let mut budget = ReadBudget::new(Instant::now());
        budget.chain_commits_left = 0;
        let context = ReadContext {
            repo: &repo,
            root: dir.path(),
            directory: dir.path(),
            project: "project",
            ticket: "ticket",
        };
        assert_eq!(
            whole_attempt_changes(
                &context,
                (base, tip),
                ProjectFileState::Completed,
                &attempt,
                true,
                &mut budget,
                &mut evidence
            ),
            Ok(false)
        );
        assert_eq!(evidence.changes.len(), 2);
        assert!(
            evidence
                .changes
                .iter()
                .all(|change| !change.added && change.current_attempt)
        );
        assert!(evidence.edges.is_empty());

        let mut budget = ReadBudget::new(Instant::now());
        budget.paths_left = 1;
        let limited = compare_trees(&repo, base, tip, &mut budget).unwrap();
        assert_eq!(limited.stopped, Some(DiffStop::Path));
        assert_eq!(limited.changes.len(), 1);
        let mut budget = ReadBudget::new(Instant::now());
        budget.tree_entries_left = 1;
        assert_eq!(
            compare_trees(&repo, base, tip, &mut budget)
                .unwrap()
                .stopped,
            Some(DiffStop::Tree)
        );
        let mut budget = ReadBudget::new(Instant::now() - Duration::from_secs(9));
        assert_eq!(
            compare_trees(&repo, base, tip, &mut budget)
                .unwrap()
                .stopped,
            Some(DiffStop::Time)
        );
    }

    #[test]
    fn comparison_path_limit_preserves_collected_changes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init_bare(dir.path()).unwrap();
        let blob = repo.write_blob(b"same").unwrap().detach();
        let empty = gix::ObjectId::empty_tree(repo.object_hash());
        let base = commit(&repo, empty, "refs/heads/base");
        let mut tree = repo.edit_tree(empty).unwrap();
        for index in 0..4_001 {
            let name = index.to_string();
            tree.upsert(name.as_str(), EntryKind::Blob, blob).unwrap();
        }
        let tip = commit(&repo, tree.write().unwrap().detach(), "refs/heads/tip");
        let result = compare_trees(&repo, base, tip, &mut ReadBudget::new(Instant::now())).unwrap();
        assert_eq!(result.stopped, Some(DiffStop::Path));
        assert_eq!(result.changes.len(), 4_000);
    }
}
