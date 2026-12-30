//! Typed evidence for a ticket's recorded review basis.

use std::path::{Component, Path};
use std::time::Instant;

use aves::utils::database::connect_database;
use gix::object::tree::EntryKind;
use jj_lib::config::StackedConfig;
use jj_lib::diff_presentation::LineCompareMode;
use jj_lib::diff_presentation::unified::{DiffLineType, unified_diff_hunks};
use jj_lib::merge::Diff;
use jj_lib::settings::UserSettings;

use super::file_evidence::{ReadBudget, ReadContext, bind_attempt, compare_trees};
use super::git_reads::supported_evidence_root;
use super::task_attribution::{CaptureHistory, annotate_capture_tasks, matching_lines, read_live_attribution};
use crate::project::instructions::TEXT_LIMIT;
use crate::project::types::{
    FileEvidenceAttempt, LiveReviewBasis, ProjectFileNote, ProjectFileNoteReason, ProjectFileState, ReviewBasis,
    ReviewBasisState, ReviewBasisUnavailable, ReviewCommitPair, ReviewDiffLine, ReviewDiffLineKind, ReviewDiffOutcome,
    ReviewDiffSection, ReviewEntryKind, ReviewEntryState, ReviewFileDiff, ReviewHunk, ReviewLandingDelta,
    ReviewPathDelta, ReviewRecordedLanding, ReviewSectionEvidence, ReviewTaskLink, TicketFileEvidence,
};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const REVIEW_LANDINGS: &str = include_str!("queries/ticket_review_landings.sql");
const REVIEW_CHANGED_LINE_LIMIT: usize = 10_000;

/// Read only a pair issued for this ticket and path by the current review basis.
pub(in crate::project) async fn read_review_file_diff(
    project_root: &Path,
    config_dir: &Path,
    project_id: &str,
    ticket_id: &str,
    path: &str,
    pair: ReviewCommitPair,
    running: Option<FileEvidenceAttempt>,
) -> ReviewDiffOutcome {
    if !normal_path(path) {
        return ReviewDiffOutcome::Refused;
    }
    let (basis, preview) = resolve_basis(project_root, config_dir, project_id, ticket_id, running.clone(), true).await;
    let (old_path, new_path, source_path, live, sections) = match basis {
        ReviewBasisState::Landed(basis) => {
            let Some(unit) = basis.paths.into_iter().find(|unit| unit.path == path) else {
                return ReviewDiffOutcome::Refused;
            };
            let combined = unit.combined_pair.as_ref() == Some(&pair);
            let section = if combined {
                unit.landings.first()
            } else {
                unit.landings.iter().find(|section| {
                    section.base_commit == pair.base_commit && section.landed_commit == pair.landed_commit
                })
            };
            let Some(section) = section else {
                return ReviewDiffOutcome::Refused;
            };
            let new_path = if combined {
                unit.path.clone()
            } else {
                section.new_path.clone()
            };
            let sections = if combined {
                unit.landings.clone()
            } else {
                vec![section.clone()]
            };
            (
                section.old_path.clone(),
                new_path,
                unit.source_path.clone(),
                false,
                sections,
            )
        }
        ReviewBasisState::Live(basis)
            if pair.base_commit == basis.base_commit && pair.landed_commit == basis.checkpoint_commit =>
        {
            (path.to_owned(), path.to_owned(), None, true, Vec::new())
        }
        _ => return ReviewDiffOutcome::Refused,
    };
    if !normal_path(&old_path) || !normal_path(&new_path) {
        return ReviewDiffOutcome::Refused;
    }
    let root = project_root.to_owned();
    let path = path.to_owned();
    let mut outcome = tokio::task::spawn_blocking(move || {
        let mut budget = ReadBudget::new(Instant::now());
        if !supported_evidence_root(&root, budget.deadline) {
            return ReviewDiffOutcome::MissingObject;
        }
        let Ok(repo) = gix::open::Options::isolated().open(&root) else {
            return ReviewDiffOutcome::MissingObject;
        };
        let (Ok(base), Ok(tip)) = (
            gix::ObjectId::from_hex(pair.base_commit.as_bytes()),
            gix::ObjectId::from_hex(pair.landed_commit.as_bytes()),
        ) else {
            return ReviewDiffOutcome::MissingObject;
        };
        let tip = preview.unwrap_or(tip);
        let (old_path, source_path) = if live {
            let Ok(comparison) = compare_trees(&repo, base, tip, &mut budget) else {
                return ReviewDiffOutcome::MissingObject;
            };
            if comparison.stopped.is_some() {
                return ReviewDiffOutcome::Refused;
            }
            let Some(change) = comparison
                .changes
                .into_iter()
                .find(|change| change.path == path)
            else {
                return ReviewDiffOutcome::Refused;
            };
            let old = change.renamed_from.clone().unwrap_or_else(|| path.clone());
            (old, change.renamed_from)
        } else {
            (old_path, source_path)
        };
        if !normal_path(&old_path) {
            return ReviewDiffOutcome::Refused;
        }
        let old = match read_diff_blob(&repo, base, &old_path) {
            Ok(value) => value,
            Err(state) => return state,
        };
        let new = match read_diff_blob(&repo, tip, &new_path) {
            Ok(value) => value,
            Err(state) => return state,
        };
        if old.is_none() && new.is_none() {
            return ReviewDiffOutcome::NotAFile;
        }
        let old_kind = old.as_ref().map(|(kind, _)| kind);
        let new_kind = new.as_ref().map(|(kind, _)| kind);
        let old_bytes = old.as_ref().map_or(&[][..], |(_, bytes)| bytes.as_slice());
        let new_bytes = new.as_ref().map_or(&[][..], |(_, bytes)| bytes.as_slice());
        if old_kind.is_some() && new_kind.is_some() && old_kind != new_kind && old_bytes == new_bytes {
            return ReviewDiffOutcome::EntryKindChanged;
        }
        let hunks = match diff_hunks(old_bytes, new_bytes) {
            Ok(hunks) => hunks,
            Err(state) => return state,
        };
        ReviewDiffOutcome::Diff(ReviewFileDiff {
            path,
            source_path,
            sections: vec![ReviewDiffSection {
                base_commit: pair.base_commit,
                landed_commit: pair.landed_commit,
                old_path,
                new_path,
                hunks,
            }],
        })
    })
    .await
    .unwrap_or(ReviewDiffOutcome::MissingObject);
    if let ReviewDiffOutcome::Diff(diff) = &mut outcome {
        let mut sources = sections;
        if let Some(attempt) = running.filter(|_| live) {
            sources.push(ReviewLandingDelta {
                stage_number: attempt.stage_number,
                execution_id: attempt.execution_id,
                base_commit: diff.sections[0].base_commit.clone(),
                landed_commit: diff.sections[0].landed_commit.clone(),
                old_path: diff.sections[0].old_path.clone(),
                new_path: diff.sections[0].new_path.clone(),
                evidence: ReviewSectionEvidence::Available {
                    old: ReviewEntryState::Absent,
                    new: ReviewEntryState::Absent,
                },
            });
        }
        annotate_review_diff(project_root, config_dir, ticket_id, &sources, diff, preview).await;
    }
    outcome
}

/// Fill hunk links only from the added lines of the corresponding recorded executions.
async fn annotate_review_diff(
    root: &Path,
    config: &Path,
    ticket: &str,
    sources: &[ReviewLandingDelta],
    diff: &mut ReviewFileDiff,
    preview: Option<gix::ObjectId>,
) {
    let mut heads = Vec::new();
    for source in sources {
        heads.push(read_live_attribution(config, &source.execution_id, ticket, source.stage_number).await);
    }
    let root = root.to_path_buf();
    let ticket = TicketId(ticket.to_owned());
    let sources = sources.to_vec();
    let target = diff.sections[0].clone();
    let runtime = tokio::runtime::Handle::current();
    let links = tokio::task::spawn_blocking(move || {
        let repo = gix::open::Options::isolated().open(&root).ok()?;
        let target_id = gix::ObjectId::from_hex(target.landed_commit.as_bytes()).ok()?;
        let target_bytes = read_diff_blob(&repo, preview.unwrap_or(target_id), &target.new_path)
            .ok()??
            .1;
        let target_text = std::str::from_utf8(&target_bytes).ok()?;
        let cache = tempfile::tempdir().ok()?;
        let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None).ok()?;
        let mut claims: Vec<Vec<ReviewTaskLink>> = vec![Vec::new(); target_text.lines().count()];
        let target_lines: Vec<_> = target_text.split_inclusive('\n').collect();
        let mut target_counts = std::collections::HashMap::new();
        for line in &target_lines {
            *target_counts.entry(*line).or_insert(0_usize) += 1;
        }
        let single = sources.len() == 1;
        let mut ambiguous = std::collections::HashSet::new();
        for (source, head) in sources.iter().zip(heads) {
            let (Ok(base), Ok(tip)) = (
                gix::ObjectId::from_hex(source.base_commit.as_bytes()),
                gix::ObjectId::from_hex(source.landed_commit.as_bytes()),
            ) else {
                continue;
            };
            let Ok(old) = read_diff_blob(&repo, base, &source.old_path) else {
                continue;
            };
            let Ok(Some((_, after))) = read_diff_blob(&repo, preview.unwrap_or(tip), &source.new_path) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&after) else {
                continue;
            };
            let Ok(hunks) = diff_hunks(old.as_ref().map_or(&[][..], |(_, bytes)| bytes.as_slice()), &after) else {
                continue;
            };
            let attribution = head.and_then(|head| {
                runtime.block_on(annotate_capture_tasks(
                    &settings,
                    cache.path(),
                    CaptureHistory {
                        root: &root,
                        head: &head,
                        base: &source.base_commit,
                    },
                    &ticket,
                    source.stage_number,
                    Path::new(&source.new_path),
                    text,
                ))
            });
            let added: std::collections::HashSet<usize> = hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|line| line.kind == ReviewDiffLineKind::Added)
                .filter_map(|line| line.new_line.map(|n| n as usize - 1))
                .collect();
            let source_lines: Vec<_> = text.split_inclusive('\n').collect();
            let mut source_counts = std::collections::HashMap::new();
            for line in &source_lines {
                *source_counts.entry(*line).or_insert(0_usize) += 1;
            }
            if !single {
                for index in &added {
                    if let Some(line) = source_lines.get(*index)
                        && (source_counts.get(line) != Some(&1) || target_counts.get(line).copied().unwrap_or(0) > 1)
                    {
                        ambiguous.insert((*line).to_owned());
                    }
                }
            }
            for (target_index, mapped) in matching_lines(&after, &target_bytes)
                .into_iter()
                .enumerate()
            {
                let Some(index) = mapped.filter(|index| added.contains(index)) else {
                    continue;
                };
                let Some(line) = source_lines.get(index) else { continue };
                if !single && (source_counts.get(line) != Some(&1) || target_counts.get(line) != Some(&1)) {
                    continue;
                }
                if let Some(task_id) = attribution
                    .as_ref()
                    .and_then(|lines| lines.get(index))
                    .and_then(|line| line.task_id.clone())
                {
                    if let Some(claim) = claims.get_mut(target_index) {
                        claim.push(ReviewTaskLink {
                            task_id,
                            stage_number: source.stage_number,
                        });
                    }
                } else if let Some(claim) = claims.get_mut(target_index) {
                    // An unattributed competing landing still makes the alignment ambiguous.
                    claim.push(ReviewTaskLink {
                        task_id: String::new(),
                        stage_number: source.stage_number,
                    });
                }
            }
        }
        for (index, line) in target_lines.iter().enumerate() {
            if ambiguous.contains(*line) {
                claims[index].clear();
            }
        }
        Some(claims)
    })
    .await
    .ok()
    .flatten();
    let Some(claims) = links else { return };
    apply_hunk_links(&mut diff.sections[0].hunks, &claims);
}

fn apply_hunk_links(hunks: &mut [ReviewHunk], claims: &[Vec<ReviewTaskLink>]) {
    for hunk in hunks {
        for line in hunk
            .lines
            .iter()
            .filter(|line| line.kind == ReviewDiffLineKind::Added)
        {
            let Some(claim) = line.new_line.and_then(|n| claims.get(n as usize - 1)) else {
                continue;
            };
            if let [link] = claim.as_slice()
                && !link.task_id.is_empty()
                && !hunk.tasks.contains(link)
            {
                hunk.tasks.push(link.clone());
            }
        }
    }
}

fn normal_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn read_diff_blob(
    repo: &gix::Repository,
    commit: gix::ObjectId,
    path: &str,
) -> Result<Option<(EntryKind, Vec<u8>)>, ReviewDiffOutcome> {
    let tree = repo
        .find_object(commit)
        .map_err(|_| ReviewDiffOutcome::MissingObject)?
        .peel_to_tree()
        .map_err(|_| ReviewDiffOutcome::MissingObject)?;
    let Some(entry) = tree
        .lookup_entry_by_path(Path::new(path))
        .map_err(|_| ReviewDiffOutcome::MissingObject)?
    else {
        return Ok(None);
    };
    let kind = entry.mode().kind();
    if !matches!(kind, EntryKind::Blob | EntryKind::BlobExecutable) {
        return Err(ReviewDiffOutcome::NotAFile);
    }
    let header = repo
        .find_header(entry.object_id())
        .map_err(|_| ReviewDiffOutcome::MissingObject)?;
    if header.kind() != gix::objs::Kind::Blob {
        return Err(ReviewDiffOutcome::NotAFile);
    }
    if header.size() > TEXT_LIMIT {
        return Err(ReviewDiffOutcome::TooLarge);
    }
    let object = entry
        .object()
        .map_err(|_| ReviewDiffOutcome::MissingObject)?;
    let bytes = object.data.clone();
    if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
        return Err(ReviewDiffOutcome::Binary);
    }
    Ok(Some((kind, bytes)))
}

fn diff_hunks(old: &[u8], new: &[u8]) -> Result<Vec<ReviewHunk>, ReviewDiffOutcome> {
    let mut result = Vec::new();
    let mut changed = 0_usize;
    for hunk in unified_diff_hunks(Diff::new(old.into(), new.into()), 3, LineCompareMode::Exact) {
        let old_len = hunk.left_line_range.len();
        let new_len = hunk.right_line_range.len();
        let old_start = hunk.left_line_range.start + usize::from(old_len != 0);
        let new_start = hunk.right_line_range.start + usize::from(new_len != 0);
        let (mut old_line, mut new_line) = (hunk.left_line_range.start + 1, hunk.right_line_range.start + 1);
        let mut lines = Vec::new();
        for (kind, tokens) in hunk.lines {
            let (kind, has_old, has_new) = match kind {
                DiffLineType::Context => (ReviewDiffLineKind::Context, true, true),
                DiffLineType::Removed => (ReviewDiffLineKind::Removed, true, false),
                DiffLineType::Added => (ReviewDiffLineKind::Added, false, true),
            };
            if kind != ReviewDiffLineKind::Context {
                changed += 1;
                if changed > REVIEW_CHANGED_LINE_LIMIT {
                    return Err(ReviewDiffOutcome::TooManyLines);
                }
            }
            let bytes: Vec<u8> = tokens
                .into_iter()
                .flat_map(|(_, token)| token.iter().copied())
                .collect();
            let text = String::from_utf8(bytes).map_err(|_| ReviewDiffOutcome::Binary)?;
            lines.push(ReviewDiffLine {
                kind,
                old_line: has_old.then_some(u32::try_from(old_line).map_err(|_| ReviewDiffOutcome::TooManyLines)?),
                new_line: has_new.then_some(u32::try_from(new_line).map_err(|_| ReviewDiffOutcome::TooManyLines)?),
                text,
            });
            old_line += usize::from(has_old);
            new_line += usize::from(has_new);
        }
        result.push(ReviewHunk {
            old_start: u32::try_from(old_start).map_err(|_| ReviewDiffOutcome::TooManyLines)?,
            old_len: u32::try_from(old_len).map_err(|_| ReviewDiffOutcome::TooManyLines)?,
            new_start: u32::try_from(new_start).map_err(|_| ReviewDiffOutcome::TooManyLines)?,
            new_len: u32::try_from(new_len).map_err(|_| ReviewDiffOutcome::TooManyLines)?,
            lines,
            tasks: Vec::new(),
        });
    }
    Ok(result)
}

/// Read accepted landing evidence without consulting the working copy.
pub(in crate::project) async fn read_review_basis(
    project_root: &Path,
    config_dir: &Path,
    project_id: &str,
    ticket_id: &str,
    running: Option<FileEvidenceAttempt>,
) -> ReviewBasisState {
    resolve_basis(project_root, config_dir, project_id, ticket_id, running, false)
        .await
        .0
}

/// Keep the checkpoint as the authorization pair; only a diff read needs the current working tree.
async fn resolve_basis(
    project_root: &Path,
    config_dir: &Path,
    project_id: &str,
    ticket_id: &str,
    running: Option<FileEvidenceAttempt>,
    include_preview: bool,
) -> (ReviewBasisState, Option<gix::ObjectId>) {
    let root = project_root.to_path_buf();
    let directory = config_dir.to_path_buf();
    let project = project_id.to_owned();
    let ticket = ticket_id.to_owned();
    let started = Instant::now();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut budget = ReadBudget::new(started);
        if !supported_evidence_root(&root, budget.deadline) {
            return (
                ReviewBasisState::Unavailable(if Instant::now() >= budget.deadline {
                    ReviewBasisUnavailable::TimeBound
                } else {
                    ReviewBasisUnavailable::UnsupportedRoot
                }),
                None,
            );
        }
        let Ok(repo) = gix::open::Options::isolated().open(&root) else {
            return (
                ReviewBasisState::Unavailable(ReviewBasisUnavailable::MissingObject),
                None,
            );
        };
        let context = ReadContext {
            repo: &repo,
            root: &root,
            directory: &directory,
            project: &project,
            ticket: &ticket,
        };
        let mut preview = None;
        let state = runtime.block_on(read_basis(
            &context,
            &mut budget,
            running,
            include_preview.then_some(&mut preview),
        ));
        (state, preview)
    })
    .await
    .unwrap_or((
        ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord),
        None,
    ))
}

async fn read_basis(
    context: &ReadContext<'_>,
    budget: &mut ReadBudget,
    running: Option<FileEvidenceAttempt>,
    preview: Option<&mut Option<gix::ObjectId>>,
) -> ReviewBasisState {
    if let Some(attempt) = running {
        let Ok(db) = open_local_db(context.directory).await else {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
        };
        let Ok(connection) = connect_database(&db).await else {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
        };
        let mut evidence = TicketFileEvidence::default();
        let Some(bound) = bind_attempt(context, &connection, &attempt, true, &mut evidence).await else {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnboundAttempt);
        };
        if bound.state != ProjectFileState::InProgress {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnboundAttempt);
        }
        if let Some(preview) = preview {
            let Ok(tree) = bound.preview_tree().await else {
                return ReviewBasisState::Unavailable(ReviewBasisUnavailable::MissingObject);
            };
            *preview = Some(tree);
        }
        let checkpoint_at_ms = context
            .repo
            .find_commit(bound.tip)
            .ok()
            .and_then(|commit| commit.time().ok())
            .and_then(|time| time.seconds.checked_mul(1000));
        return ReviewBasisState::Live(LiveReviewBasis {
            base_commit: bound.base.to_string(),
            checkpoint_commit: bound.tip.to_string(),
            checkpoint_at_ms: checkpoint_at_ms.filter(|_| bound.workspace.is_none()),
        });
    }
    read_landings(context, budget).await
}

async fn read_landings(context: &ReadContext<'_>, budget: &mut ReadBudget) -> ReviewBasisState {
    let Ok(db) = open_local_db(context.directory).await else {
        return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
    };
    let Ok(connection) = connect_database(&db).await else {
        return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
    };
    let Ok(mut rows) = connection
        .query(REVIEW_LANDINGS, (context.project, context.ticket))
        .await
    else {
        return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
    };
    let mut attempts = Vec::new();
    let mut head_unavailable = None;
    let mut stopped = None;
    loop {
        if Instant::now() >= budget.deadline {
            stopped = Some(ProjectFileNoteReason::TimeBound);
            head_unavailable.get_or_insert(ReviewBasisUnavailable::TimeBound);
            break;
        }
        let row = match rows.next().await {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(_) => return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord),
        };
        if attempts.len() >= budget.candidates_left as usize {
            stopped = Some(ProjectFileNoteReason::AttemptBound);
            head_unavailable.get_or_insert(ReviewBasisUnavailable::AttemptBound);
            break;
        }
        let (Ok(stage), Ok(flow_id), Ok(execution_id), Ok(time)) = (
            row.get::<i64>(0),
            row.get::<String>(1),
            row.get::<String>(2),
            row.get::<Option<i64>>(3),
        ) else {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
        };
        let Ok(stage_number) = u32::try_from(stage) else {
            return ReviewBasisState::Unavailable(ReviewBasisUnavailable::UnreadableLandingRecord);
        };
        if time.is_none() {
            head_unavailable.get_or_insert(ReviewBasisUnavailable::UnresolvedChronology);
        }
        attempts.push((
            FileEvidenceAttempt {
                stage_number,
                flow_id,
                execution_id,
            },
            time,
        ));
    }
    if attempts.is_empty() && stopped.is_none() {
        return ReviewBasisState::Unavailable(ReviewBasisUnavailable::NoAcceptedLanding);
    }
    let mut basis = ReviewBasis {
        landings: Vec::new(),
        paths: Vec::new(),
        head_commit: None,
        head_unavailable,
        complete: stopped.is_none(),
        notes: stopped
            .into_iter()
            .map(|reason| ProjectFileNote {
                reason,
                stage_number: None,
            })
            .collect(),
        unidentified_changes: if stopped.is_some() { None } else { Some(0) },
    };
    for (attempt, landed_at_ms) in attempts {
        let mut evidence = TicketFileEvidence::default();
        let bound = bind_attempt(context, &connection, &attempt, false, &mut evidence).await;
        basis.notes.extend(evidence.notes);
        let Some(bound) = bound.filter(|bound| bound.state == ProjectFileState::Completed) else {
            basis.complete = false;
            basis.unidentified_changes = None;
            basis.head_commit = None;
            basis
                .head_unavailable
                .get_or_insert(ReviewBasisUnavailable::UnreadableLandingRecord);
            continue;
        };
        basis.landings.push(ReviewRecordedLanding {
            stage_number: attempt.stage_number,
            execution_id: attempt.execution_id.clone(),
            base_commit: bound.base.to_string(),
            landed_commit: bound.tip.to_string(),
            landed_at_ms,
        });
        let comparison = match compare_trees(context.repo, bound.base, bound.tip, budget) {
            Ok(comparison) => comparison,
            Err(_) => {
                basis.complete = false;
                basis.unidentified_changes = None;
                basis.notes.push(ProjectFileNote {
                    reason: ProjectFileNoteReason::MissingObject,
                    stage_number: Some(attempt.stage_number),
                });
                if basis.head_unavailable.is_none() {
                    basis.head_commit = Some(bound.tip.to_string());
                }
                continue;
            }
        };
        let mut sections = Vec::new();
        for change in comparison.changes {
            let old_path = change
                .renamed_from
                .clone()
                .unwrap_or_else(|| change.path.clone());
            let evidence = match (
                read_entry(context.repo, bound.base, &old_path),
                read_entry(context.repo, bound.tip, &change.path),
            ) {
                (Some(old), Some(new)) => ReviewSectionEvidence::Available { old, new },
                _ => ReviewSectionEvidence::Unavailable(ReviewBasisUnavailable::MissingObject),
            };
            if matches!(evidence, ReviewSectionEvidence::Unavailable(_)) {
                basis.complete = false;
                basis.notes.push(ProjectFileNote {
                    reason: ProjectFileNoteReason::MissingObject,
                    stage_number: Some(attempt.stage_number),
                });
            }
            let landing = ReviewLandingDelta {
                stage_number: attempt.stage_number,
                execution_id: attempt.execution_id.clone(),
                base_commit: bound.base.to_string(),
                landed_commit: bound.tip.to_string(),
                old_path: old_path.clone(),
                new_path: change.path.clone(),
                evidence,
            };
            sections.push(landing);
        }
        group_landing(&mut basis.paths, sections);
        if let Some(stop) = comparison.stopped {
            let reason = match stop {
                super::file_evidence::DiffStop::Path => ProjectFileNoteReason::PathBound,
                super::file_evidence::DiffStop::Tree => ProjectFileNoteReason::TreeBound,
                super::file_evidence::DiffStop::Time => ProjectFileNoteReason::TimeBound,
            };
            basis.notes.push(ProjectFileNote {
                reason,
                stage_number: Some(attempt.stage_number),
            });
            basis.complete = false;
            basis.unidentified_changes = None;
        }
        if basis.head_unavailable.is_none() {
            basis.head_commit = Some(bound.tip.to_string());
        }
    }
    if basis.head_unavailable.is_some() {
        basis.head_commit = None;
    }
    if basis.head_unavailable.is_none() {
        for unit in &mut basis.paths {
            compose_unit(context.repo, unit, budget);
        }
        if Instant::now() >= budget.deadline {
            basis.complete = false;
            basis.unidentified_changes = None;
            basis.notes.push(ProjectFileNote {
                reason: ProjectFileNoteReason::TimeBound,
                stage_number: None,
            });
        }
    }
    ReviewBasisState::Landed(basis)
}

/// Match only against the units as they stood before this landing.
fn group_landing(units: &mut Vec<ReviewPathDelta>, mut sections: Vec<ReviewLandingDelta>) {
    let existing = units.len();
    let mut used = vec![false; existing];
    // A rename away owns the old path before an addition can reuse it.
    sections.sort_by_key(|section| {
        matches!(
            section.evidence,
            ReviewSectionEvidence::Available {
                old: ReviewEntryState::Absent,
                ..
            }
        )
    });
    let matches: Vec<_> = sections
        .iter()
        .map(|section| {
            let candidates: Vec<_> = units[..existing]
                .iter()
                .enumerate()
                .filter_map(|(index, unit)| (unit.path == section.old_path).then_some(index))
                .collect();
            (candidates.len() == 1).then(|| candidates[0])
        })
        .collect();
    for (section, candidate) in sections.into_iter().zip(matches) {
        if let Some(index) = candidate.filter(|index| !used[*index]) {
            used[index] = true;
            let unit = &mut units[index];
            if unit.source_path.is_none() && section.old_path != section.new_path {
                unit.source_path = Some(section.old_path.clone());
            }
            unit.path = section.new_path.clone();
            unit.landings.push(section);
        } else {
            units.push(ReviewPathDelta {
                path: section.new_path.clone(),
                source_path: (section.old_path != section.new_path).then(|| section.old_path.clone()),
                landings: vec![section],
                composed: false,
                combined_pair: None,
            });
        }
    }
}

fn compose_unit(repo: &gix::Repository, unit: &mut ReviewPathDelta, budget: &ReadBudget) {
    if unit
        .landings
        .iter()
        .any(|landing| matches!(landing.evidence, ReviewSectionEvidence::Unavailable(_)))
    {
        return;
    }
    for pair in unit.landings.windows(2) {
        if Instant::now() >= budget.deadline || pair[0].new_path != pair[1].old_path {
            return;
        }
        let (Ok(previous), Ok(next)) = (
            gix::ObjectId::from_hex(pair[0].landed_commit.as_bytes()),
            gix::ObjectId::from_hex(pair[1].base_commit.as_bytes()),
        ) else {
            return;
        };
        let before = read_entry(repo, previous, &pair[0].new_path);
        let after = read_entry(repo, next, &pair[1].old_path);
        if before.is_none() || before != after {
            return;
        }
    }
    if let (Some(first), Some(last)) = (unit.landings.first(), unit.landings.last()) {
        unit.composed = true;
        unit.combined_pair = Some(ReviewCommitPair {
            base_commit: first.base_commit.clone(),
            landed_commit: last.landed_commit.clone(),
        });
    }
}

fn read_entry(repo: &gix::Repository, commit: gix::ObjectId, path: &str) -> Option<ReviewEntryState> {
    let tree = repo.find_commit(commit).ok()?.tree().ok()?;
    let Some(entry) = tree.lookup_entry_by_path(Path::new(path)).ok()? else {
        return Some(ReviewEntryState::Absent);
    };
    let kind = match entry.mode().kind() {
        EntryKind::Blob => ReviewEntryKind::Blob,
        EntryKind::BlobExecutable => ReviewEntryKind::Executable,
        EntryKind::Link => ReviewEntryKind::Link,
        _ => return None,
    };
    Some(ReviewEntryState::Present {
        blob: entry.object().ok()?.id.to_string(),
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::{ReviewEntryKind, ReviewEntryState, ReviewLandingDelta, ReviewSectionEvidence, group_landing};

    #[test]
    fn hunk_links_only_distinct_unambiguous_added_line_tasks() {
        use super::{ReviewTaskLink, apply_hunk_links, diff_hunks};
        let mut hunks = diff_hunks(b"old\n", b"first\nsecond\nthird\n").unwrap();
        let link = ReviewTaskLink {
            task_id: "one".into(),
            stage_number: 2,
        };
        let other = ReviewTaskLink {
            task_id: "two".into(),
            stage_number: 3,
        };
        apply_hunk_links(&mut hunks, &[vec![link.clone()], vec![], vec![link.clone(), other]]);
        assert_eq!(hunks[0].tasks, vec![link]);
        let mut removed = diff_hunks(b"old\n", b"").unwrap();
        apply_hunk_links(&mut removed, &[]);
        assert!(removed[0].tasks.is_empty());
    }

    #[test]
    fn diff_lines_keep_side_numbers_for_additions_and_deletions() {
        use super::{ReviewDiffLineKind, diff_hunks};
        let hunks = diff_hunks(b"old\nshared\n", b"new\nshared\n").unwrap();
        assert_eq!(hunks.len(), 1);
        assert_eq!(
            (
                hunks[0].old_start,
                hunks[0].old_len,
                hunks[0].new_start,
                hunks[0].new_len
            ),
            (1, 2, 1, 2)
        );
        assert_eq!(
            hunks[0]
                .lines
                .iter()
                .map(|line| (line.kind, line.old_line, line.new_line))
                .collect::<Vec<_>>(),
            [
                (ReviewDiffLineKind::Removed, Some(1), None),
                (ReviewDiffLineKind::Added, None, Some(1)),
                (ReviewDiffLineKind::Context, Some(2), Some(2)),
            ]
        );
        let added = diff_hunks(b"", b"new\n").unwrap();
        assert_eq!(
            (added[0].old_start, added[0].old_len, added[0].lines[0].old_line),
            (0, 0, None)
        );
        let deleted = diff_hunks(b"old\n", b"").unwrap();
        assert_eq!(
            (deleted[0].new_start, deleted[0].new_len, deleted[0].lines[0].new_line),
            (0, 0, None)
        );
    }

    #[test]
    fn review_paths_reject_non_normal_components() {
        for path in ["", "/a", "../a", "a/../b", "a/./b", "a//b", "a/"] {
            assert!(!super::normal_path(path));
        }
        assert!(super::normal_path("a/b"));
    }

    fn entry(blob: &str) -> ReviewEntryState {
        ReviewEntryState::Present {
            blob: blob.into(),
            kind: ReviewEntryKind::Blob,
        }
    }

    fn section(
        run: &str,
        old_path: &str,
        new_path: &str,
        old: ReviewEntryState,
        new: ReviewEntryState,
    ) -> ReviewLandingDelta {
        ReviewLandingDelta {
            stage_number: 1,
            execution_id: run.into(),
            base_commit: "base".into(),
            landed_commit: "tip".into(),
            old_path: old_path.into(),
            new_path: new_path.into(),
            evidence: ReviewSectionEvidence::Available { old, new },
        }
    }

    #[test]
    fn rename_then_edit_retains_original_source_and_sections() {
        let mut units = Vec::new();
        group_landing(&mut units, vec![section("one", "old", "new", entry("a"), entry("a"))]);
        group_landing(&mut units, vec![section("two", "new", "new", entry("a"), entry("b"))]);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].path, "new");
        assert_eq!(units[0].source_path.as_deref(), Some("old"));
        assert_eq!(units[0].landings.len(), 2);
        assert_eq!(units[0].landings[1].old_path, "new");
    }

    #[test]
    fn simultaneous_renames_use_pre_landing_paths() {
        let mut units = Vec::new();
        group_landing(
            &mut units,
            vec![
                section("one", "a", "a", ReviewEntryState::Absent, entry("a")),
                section("one", "b", "b", ReviewEntryState::Absent, entry("b")),
            ],
        );
        group_landing(
            &mut units,
            vec![
                section("two", "a", "b", entry("a"), entry("a")),
                section("two", "b", "c", entry("b"), entry("b")),
            ],
        );
        assert_eq!(units.len(), 2);
        assert_eq!(
            (&units[0].path, units[0].source_path.as_deref()),
            (&"b".to_owned(), Some("a"))
        );
        assert_eq!(
            (&units[1].path, units[1].source_path.as_deref()),
            (&"c".to_owned(), Some("b"))
        );
        assert_eq!(units[0].landings.len(), 2);
        assert_eq!(units[1].landings.len(), 2);
    }

    #[test]
    fn addition_at_renamed_source_is_a_separate_unit() {
        let mut units = Vec::new();
        group_landing(
            &mut units,
            vec![section("one", "a", "a", ReviewEntryState::Absent, entry("a"))],
        );
        group_landing(
            &mut units,
            vec![
                section("two", "a", "a", ReviewEntryState::Absent, entry("new")),
                section("two", "a", "b", entry("a"), entry("a")),
            ],
        );
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].path, "b");
        assert_eq!(units[0].landings.len(), 2);
        assert_eq!(units[1].path, "a");
        assert_eq!(units[1].landings.len(), 1);
    }

    #[test]
    fn changed_presence_across_seam_remains_one_unit() {
        let mut units = Vec::new();
        group_landing(
            &mut units,
            vec![section("one", "a", "a", entry("a"), ReviewEntryState::Absent)],
        );
        group_landing(
            &mut units,
            vec![section("two", "a", "a", entry("external"), entry("b"))],
        );
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].landings.len(), 2);
        assert!(!units[0].composed);
    }
}
