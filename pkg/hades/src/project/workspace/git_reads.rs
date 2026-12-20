use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::WorkspaceError;
use crate::gate::{GateDecision, GateOpening, GateVote};

const HISTORY_LIMIT: usize = 64;
const GRAPH_LIMIT: usize = 512;
const STATUS_LIMIT: usize = 256;
const REF_LIMIT: usize = 256;

/// Captures the checked-out branch identity, never guessing a default branch.
pub(crate) async fn checked_out_branch(root: PathBuf) -> Result<Option<String>, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        if !supported_root(&root) {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        let repo = gix::open::Options::isolated()
            .open(root)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let head = repo
            .head()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        Ok(head.referent_name().map(|name| name.as_bstr().to_string()))
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

/// Reject linked Git directories and alternate object stores rather than following external paths.
pub(crate) fn supported_root(root: &Path) -> bool {
    let git = root.join(".git");
    let Ok(metadata) = std::fs::symlink_metadata(&git) else {
        return false;
    };
    metadata.is_dir()
        && !metadata.file_type().is_symlink()
        && !git.join("commondir").exists()
        && !git.join("objects/info/alternates").exists()
}

/// Refuse object-store paths redirected beyond the project's Git directory.
pub(super) fn supported_evidence_root(root: &Path, deadline: Instant) -> bool {
    let git = root.join(".git");
    let Ok(metadata) = std::fs::symlink_metadata(&git) else {
        return false;
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return false;
    }
    let Ok(git) = git.canonicalize() else { return false };
    let objects = git.join("objects");
    let safe_dir = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
            && path
                .canonicalize()
                .is_ok_and(|resolved| resolved.starts_with(&git))
    };
    if !safe_dir(&objects) || !supported_root(root) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(&objects) else {
        return false;
    };
    for entry in entries {
        if Instant::now() >= deadline {
            return false;
        }
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let fanout = name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit());
        if !fanout && name != "pack" && name != "info" {
            continue;
        }
        let path = entry.path();
        if !safe_dir(&path) {
            return false;
        }
        let Ok(children) = std::fs::read_dir(path) else {
            return false;
        };
        for child in children {
            if Instant::now() >= deadline {
                return false;
            }
            let Ok(child) = child else { return false };
            let Ok(metadata) = std::fs::symlink_metadata(child.path()) else {
                return false;
            };
            if metadata.file_type().is_symlink() {
                return false;
            }
        }
    }
    Instant::now() < deadline
}

/// Bounded working-copy status; unavailable is not an empty working copy.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub enum ProjectDirtyCount {
    Available { files: usize },
    Truncated { at_least: usize },
    Unavailable,
}

/// Reads status without persisting the optional refreshed index.
pub(crate) async fn read_dirty_count(root: PathBuf) -> Result<ProjectDirtyCount, WorkspaceError> {
    let interrupted = Arc::new(AtomicBool::new(false));
    let worker_flag = interrupted.clone();
    let mut worker = tokio::task::spawn_blocking(move || {
        let result = (|| {
            if !supported_root(&root) {
                return None;
            }
            let repo = gix::open::Options::isolated().open(root).ok()?;
            if repo
                .config_snapshot()
                .plumbing()
                .sections_by_name("filter")
                .is_some()
            {
                return None;
            }
            let status = repo
                .status(gix::progress::Discard)
                .ok()?
                .untracked_files(gix::status::UntrackedFiles::Files)
                .index_worktree_submodules(None)
                .should_interrupt_owned(worker_flag.clone());
            let mut paths = HashSet::new();
            for item in status.into_iter(Vec::new()).ok()? {
                let item = item.ok()?;
                paths.insert(item.location().to_vec());
                if paths.len() >= STATUS_LIMIT {
                    worker_flag.store(true, Ordering::Release);
                    return Some(ProjectDirtyCount::Truncated { at_least: paths.len() });
                }
            }
            if worker_flag.load(Ordering::Acquire) {
                None
            } else {
                Some(ProjectDirtyCount::Available { files: paths.len() })
            }
        })();
        result.unwrap_or(ProjectDirtyCount::Unavailable)
    });
    match tokio::time::timeout(Duration::from_secs(2), &mut worker).await {
        Ok(result) => result.map_err(WorkspaceError::JobRecordWorker),
        Err(_) => {
            interrupted.store(true, Ordering::Release);
            Ok(ProjectDirtyCount::Unavailable)
        }
    }
}

/// A bounded comparison against the current project HEAD.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub enum ProjectRefComparison {
    /// Both complete ancestry walks fit within the limit.
    Available { ahead: usize, behind: usize },
    /// No project HEAD exists yet.
    UnbornHead,
    /// The requested ticket ref does not exist.
    MissingRef,
    /// The ancestry window is insufficient for exact counts.
    Truncated,
    /// No branch was recorded for the project.
    BaseUnavailable,
    /// The recorded branch no longer resolves.
    BaseMissing,
}

/// Compares a Yach stage ref to HEAD without walking more than two bounded windows.
pub(crate) async fn compare_ref(
    root: PathBuf,
    base: Option<String>,
    name: Option<String>,
) -> Result<ProjectRefComparison, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        if !supported_root(&root) {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        let Some(base) = base else {
            return Ok(ProjectRefComparison::BaseUnavailable);
        };
        let name = name.as_deref();
        let parts: Vec<_> = name.unwrap_or_default().split('/').collect();
        if name.is_some()
            && (parts.len() != 3
                || parts[0] != "yach"
                || parts[1].is_empty()
                || parts[1].starts_with('.')
                || parts[1].ends_with('.')
                || parts[1].ends_with(".lock")
                || parts[1].contains("..")
                || parts[1]
                    .bytes()
                    .any(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'-' | b'_' | b'.'))
                || parts[2].parse::<u32>().is_err())
        {
            return Err(WorkspaceError::CommitBackRefInvalid);
        }
        let repo = gix::open::Options::isolated()
            .open(root)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let Some(base_ref) = repo
            .try_find_reference(base.as_str())
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        else {
            return Ok(ProjectRefComparison::BaseMissing);
        };
        let Some(head) = base_ref.try_id().map(|id| id.detach()) else {
            return Ok(ProjectRefComparison::BaseMissing);
        };
        let full_name = name.map(|name| ["refs/heads/", name].concat());
        let tip = if let Some(full_name) = full_name {
            let Some(reference) = repo
                .try_find_reference(full_name.as_str())
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
            else {
                return Ok(ProjectRefComparison::MissingRef);
            };
            let Some(tip) = reference.try_id().map(|id| id.detach()) else {
                return Err(WorkspaceError::CommitBackRefInvalid);
            };
            tip
        } else {
            let current = repo
                .head()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let Some(id) = current.id().map(|id| id.detach()) else {
                return Ok(ProjectRefComparison::UnbornHead);
            };
            id
        };
        if tip == head {
            return Ok(ProjectRefComparison::Available { ahead: 0, behind: 0 });
        }
        if repo
            .shallow_commits()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
            .is_some()
        {
            return Ok(ProjectRefComparison::Truncated);
        }
        let walk = |tip| -> Result<Option<HashSet<gix::ObjectId>>, WorkspaceError> {
            let walk = repo
                .rev_walk([tip])
                .use_commit_graph(false)
                .all()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let mut ids = HashSet::new();
            for item in walk.take(GRAPH_LIMIT + 1) {
                let item = item.map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                ids.insert(item.id);
                if ids.len() > GRAPH_LIMIT {
                    return Ok(None);
                }
            }
            Ok(Some(ids))
        };
        match (walk(tip)?, walk(head)?) {
            (Some(ticket), Some(main)) => Ok(ProjectRefComparison::Available {
                ahead: ticket.difference(&main).count(),
                behind: main.difference(&ticket).count(),
            }),
            _ => Ok(ProjectRefComparison::Truncated),
        }
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

/// A bounded ancestry view of the project's comparison branch.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub struct ProjectGitHistory {
    /// The effective ref for this project's comparisons.
    pub branch_ref: Option<String>,
    /// Whether the ref came from a user selection or the repository default.
    pub provenance: String,
    /// HEAD at the time of the read; absent for an unborn repository.
    pub head: Option<String>,
    /// Commit identities in bounded ancestry traversal order.
    pub commits: Vec<String>,
    /// Readable commit facts and real parent edges for the displayed history.
    #[serde(default)]
    pub graph_commits: Vec<ProjectHistoryCommit>,
    /// Whether more ancestors exist beyond this window.
    pub truncated: bool,
    /// False when no comparison ref can be resolved.
    pub available: bool,
    /// Stage refs pointing directly at a commit in this history window.
    pub landings: Vec<ProjectHistoryLanding>,
    /// The ref scan reached its limit and may have omitted matches.
    pub refs_truncated: bool,
    /// The workspace's local branches (Yach's own stage refs excluded), each at its tip.
    #[serde(default)]
    pub branches: Vec<ProjectBranch>,
    /// The branch checked out in the project folder; absent when HEAD is detached or unborn.
    #[serde(default)]
    pub checked_out: Option<String>,
}

/// One local branch of the project's repository and the commit it points at.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub struct ProjectBranch {
    /// The short name, e.g. `main` or `feat/usage-report`.
    pub name: String,
    pub commit_id: String,
    /// The tip commit's facts: its subject, author and time.
    pub tip: ProjectHistoryCommit,
    /// Commits on this branch that the base lacks, and the reverse; absent when no base is recorded or a
    /// walk exceeds its bound.
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    /// The first commits not on the base (at most `AHEAD_LISTED`), newest first, for the delete confirmation.
    pub ahead_commits: Vec<ProjectHistoryCommit>,
}

/// Repository-sourced facts for one commit, without inferred review evidence.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub struct ProjectHistoryCommit {
    pub id: String,
    pub summary: String,
    pub parents: Vec<String>,
    /// The author's name as recorded in the commit.
    #[serde(default)]
    pub author: String,
    /// When the commit was made, in seconds since the Unix epoch; absent when unreadable.
    #[serde(default)]
    pub time: Option<i64>,
}

/// A stage ref and independently matched gate and landing evidence.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub struct ProjectHistoryLanding {
    pub ticket_id: String,
    pub stage_number: u32,
    pub commit_id: String,
    pub evidence: ProjectHistoryEvidence,
}

/// Matched gate evidence for a landing, without asserting gate causality.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, JsonSchema)]
pub enum ProjectHistoryEvidence {
    MatchedOpening {
        opening: Box<GateOpening>,
        counted_votes: Vec<GateVote>,
    },
    MatchedApproval {
        decision: GateDecision,
    },
    NoDecision,
    Unavailable,
}

/// One commit's readable facts: first message line, parents, author and time.
fn history_commit(commit: &gix::Commit<'_>) -> Result<ProjectHistoryCommit, WorkspaceError> {
    let message = commit
        .message_raw()
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    Ok(ProjectHistoryCommit {
        id: commit.id.to_string(),
        summary: String::from_utf8_lossy(message.as_ref())
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(240)
            .collect(),
        parents: commit
            .parent_ids()
            .map(|parent| parent.to_string())
            .collect(),
        author: commit
            .author()
            .map(|author| author.name.to_string())
            .unwrap_or_default(),
        time: commit.time().ok().map(|time| time.seconds),
    })
}

/// The repository's local branches, bounded by `REF_LIMIT`, and the commits of each branch that the base
/// window does not already hold, walked from its tip until it meets that window (at most `BRANCH_COMMITS`).
fn read_branches(
    repo: &gix::Repository,
    base_tip: Option<gix::ObjectId>,
    window: &[String],
) -> Result<(Vec<ProjectBranch>, Vec<ProjectHistoryCommit>), WorkspaceError> {
    let base = base_tip
        .map(|tip| reachable(repo, tip))
        .transpose()?
        .flatten();
    let platform = repo
        .references()
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    let heads = platform
        .local_branches()
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    let mut seen: HashSet<String> = window.iter().cloned().collect();
    let mut branches = Vec::new();
    let mut extra = Vec::new();
    for reference in heads.take(REF_LIMIT) {
        let reference = reference.map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let name = reference.name().shorten().to_string();
        // Yach's own stage refs are landings, not the user's branches.
        if name.starts_with("yach/") {
            continue;
        }
        let Some(tip) = reference.try_id().map(|id| id.detach()) else {
            continue;
        };
        let ours = reachable(repo, tip)?;
        let (ahead, behind, ahead_ids) = match (&base, &ours) {
            (Some(base), Some(ours)) => (
                Some(ours.difference(base).count()),
                Some(base.difference(ours).count()),
                ours.difference(base).copied().collect::<Vec<_>>(),
            ),
            _ => (None, None, Vec::new()),
        };
        let mut ahead_commits = ahead_ids
            .into_iter()
            .map(|id| {
                repo.find_commit(id)
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))
                    .and_then(|commit| history_commit(&commit))
            })
            .collect::<Result<Vec<_>, _>>()?;
        ahead_commits.sort_by_key(|commit| std::cmp::Reverse(commit.time.unwrap_or(i64::MIN)));
        ahead_commits.truncate(AHEAD_LISTED);
        let tip_commit = repo
            .find_commit(tip)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        branches.push(ProjectBranch {
            name,
            commit_id: tip.to_string(),
            tip: history_commit(&tip_commit)?,
            ahead,
            behind,
            ahead_commits,
        });
        let walk = repo
            .rev_walk([tip])
            .use_commit_graph(false)
            .all()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        for item in walk.take(BRANCH_COMMITS) {
            let id = item
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .id;
            if !seen.insert(id.to_string()) {
                break;
            }
            let commit = repo
                .find_commit(id)
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            extra.push(history_commit(&commit)?);
        }
    }
    Ok((branches, extra))
}

/// The most commits one branch adds to the change map beyond the base branch's window.
const BRANCH_COMMITS: usize = 200;
/// How many of a branch's commits not on the base its delete confirmation lists.
const AHEAD_LISTED: usize = 20;

/// Every commit reachable from `tip`, or none when the walk exceeds `GRAPH_LIMIT`.
fn reachable(repo: &gix::Repository, tip: gix::ObjectId) -> Result<Option<HashSet<gix::ObjectId>>, WorkspaceError> {
    let walk = repo
        .rev_walk([tip])
        .use_commit_graph(false)
        .all()
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    let mut ids = HashSet::new();
    for item in walk.take(GRAPH_LIMIT + 1) {
        ids.insert(
            item.map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .id,
        );
        if ids.len() > GRAPH_LIMIT {
            return Ok(None);
        }
    }
    Ok(Some(ids))
}

/// Resolves a local override, or follows the configured fetch remote's locally recorded default.
pub(in crate::project) async fn resolve_comparison_base(
    root: PathBuf,
    selected: Option<String>,
) -> Result<(Option<String>, String), WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        if !supported_root(&root) {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        let repo = gix::open::Options::isolated()
            .open(root)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let exists = |name: &str| {
            repo.try_find_reference(name)
                .map(|reference| reference.is_some_and(|reference| reference.try_id().is_some()))
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))
        };
        if let Some(selected) = selected
            && exists(&selected)?
        {
            return Ok((Some(selected), "selected".to_owned()));
        }
        let base = if let Some(remote) = repo.remote_default_name(gix::remote::Direction::Fetch) {
            let prefix = ["refs/remotes/", &remote.to_string(), "/"].concat();
            let head = [prefix.as_str(), "HEAD"].concat();
            let reference = repo
                .try_find_reference(head.as_str())
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            match reference.as_ref().map(gix::Reference::target) {
                Some(gix::refs::TargetRef::Symbolic(target)) => {
                    let target = target.as_bstr().to_string();
                    if let Some(branch) = target.strip_prefix(&prefix) {
                        let local = ["refs/heads/", branch].concat();
                        if exists(&local)? {
                            Some(local)
                        } else if exists(&target)? {
                            Some(target)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        Ok((base, "repository_default".to_owned()))
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

/// Reads the comparison branch and the other local branches without changing the repository.
pub(crate) async fn read_history(
    root: PathBuf,
    base: Option<String>,
    provenance: String,
) -> Result<ProjectGitHistory, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        if !supported_root(&root) {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        let repo = gix::open::Options::isolated()
            .open(root)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let checked_out = repo
            .head_name()
            .ok()
            .flatten()
            .map(|name| name.shorten().to_string());
        let Some(base) = base else {
            let (branches, _) = read_branches(&repo, None, &[])?;
            return Ok(ProjectGitHistory {
                branch_ref: None,
                provenance,
                head: None,
                commits: Vec::new(),
                graph_commits: Vec::new(),
                truncated: false,
                available: false,
                landings: Vec::new(),
                refs_truncated: false,
                branches,
                checked_out,
            });
        };
        let reference = repo
            .try_find_reference(base.as_str())
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let Some(id) = reference.and_then(|reference| reference.try_id().map(|id| id.detach())) else {
            let (branches, _) = read_branches(&repo, None, &[])?;
            return Ok(ProjectGitHistory {
                branch_ref: Some(base),
                provenance,
                head: None,
                commits: Vec::new(),
                graph_commits: Vec::new(),
                truncated: false,
                available: false,
                landings: Vec::new(),
                refs_truncated: false,
                branches,
                checked_out,
            });
        };
        let mut walk = repo
            .rev_walk([id])
            .use_commit_graph(false)
            .all()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let mut commits = Vec::with_capacity(HISTORY_LIMIT);
        let mut graph_commits = Vec::with_capacity(HISTORY_LIMIT);
        for ancestor in walk.by_ref().take(HISTORY_LIMIT) {
            let id = ancestor
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .id;
            let commit = repo
                .find_commit(id)
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            graph_commits.push(history_commit(&commit)?);
            commits.push(id.to_string());
        }
        let truncated = walk
            .next()
            .transpose()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
            .is_some();
        let platform = repo
            .references()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let references = platform
            .prefixed("refs/heads/yach/")
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let mut landings = Vec::new();
        let mut refs_truncated = false;
        for (index, reference) in references.enumerate() {
            if index == REF_LIMIT {
                refs_truncated = true;
                break;
            }
            let reference = reference.map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let name = reference.name().as_bstr().to_string();
            let Some(suffix) = name.strip_prefix("refs/heads/yach/") else {
                continue;
            };
            let Some((ticket_id, stage)) = suffix.split_once('/') else {
                continue;
            };
            let Ok(stage_number) = stage.parse::<u32>() else {
                continue;
            };
            if ticket_id.is_empty() || stage_number == 0 || stage_number.to_string() != stage {
                continue;
            }
            let Some(commit_id) = reference.try_id().map(|id| id.to_string()) else {
                continue;
            };
            if commits.contains(&commit_id) {
                landings.push(ProjectHistoryLanding {
                    ticket_id: ticket_id.to_owned(),
                    stage_number,
                    commit_id,
                    evidence: ProjectHistoryEvidence::Unavailable,
                });
            }
        }
        let (branches, branch_commits) = read_branches(&repo, Some(id), &commits)?;
        graph_commits.extend(branch_commits);
        Ok(ProjectGitHistory {
            branch_ref: Some(base),
            provenance,
            head: Some(id.to_string()),
            commits,
            graph_commits,
            truncated,
            available: true,
            landings,
            refs_truncated,
            branches,
            checked_out,
        })
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}
