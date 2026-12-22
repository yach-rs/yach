use std::fs::create_dir_all;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use gix::object::tree::EntryKind;
use jj_lib::annotate::{FileAnnotation, FileAnnotator};
use jj_lib::backend::CommitId;
use jj_lib::commit::Commit;
use jj_lib::diff::{ContentDiff, DiffHunkKind};
use jj_lib::git;
use jj_lib::ref_name::WorkspaceName;
use jj_lib::repo::{ReadonlyRepo, Repo};
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::revset::ResolvedRevsetExpression;
use jj_lib::settings::UserSettings;
use jj_lib::workspace::Workspace;
use tempfile::{TempDir, tempdir_in};
use tokio::{runtime::Handle, task::spawn_blocking};
use uuid::Uuid;

use crate::project::actor::Actor;
use crate::project::messages::ProjectResponse;
use crate::project::types::{LandedLineAttribution, LandedSnapshotBinding, ProjectError, ProjectLandingState};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

use super::task_capture::decode_capture_description;
use super::task_capture::{read_chain, read_close, read_head};
use super::{JobRecordStore, WorkspaceIntent, supported_root};

const STAGE_EXECUTION: &str = include_str!("queries/task_capture_stage_execution.sql");
const ASSOCIATION: &str = include_str!("queries/task_capture_association_read.sql");

/// Resolve only the capture head recorded for this execution and identity.
pub(in crate::project) async fn read_live_attribution(
    config_dir: &Path,
    execution: &str,
    ticket: &str,
    stage: u32,
) -> Option<String> {
    let db = open_local_db(config_dir).await.ok()?;
    let connection = connect_database(&db).await.ok()?;
    let rows = read_chain(&connection, execution).await.ok()?;
    if rows.is_empty()
        || rows
            .iter()
            .any(|row| row.ticket_id != ticket || row.stage_number != i64::from(stage))
    {
        return None;
    }
    let head = match read_close(&connection, execution).await.ok()? {
        Some(head) => head,
        None => read_head(&connection, execution).await.ok()?,
    }?;
    (rows.last()?.commit_id == head).then_some(head)
}

#[derive(Clone)]
pub(in crate::project) struct BoundLanding {
    root: PathBuf,
    binding: LandedSnapshotBinding,
    head: String,
    base: String,
}

pub(in crate::project) struct AttributionRequest {
    pub(in crate::project) ticket_id: TicketId,
    pub(in crate::project) stage_number: u32,
    pub(in crate::project) path: PathBuf,
    pub(in crate::project) snapshot: String,
    pub(in crate::project) binding: Option<LandedSnapshotBinding>,
}

impl Actor {
    /// Read only a file bound to the current execution's durable landing.
    pub(in crate::project) async fn read_landed_file(
        bound: Option<BoundLanding>,
        path: PathBuf,
    ) -> Result<ProjectResponse, ProjectError> {
        let bound = bound.ok_or(ProjectError::ContextUnavailable)?;
        let BoundLanding { root, binding, .. } = bound;
        let commit = binding.landed_commit_id.clone();
        let content = spawn_blocking(move || read_blob(&root, &commit, &path))
            .await
            .ok()
            .flatten()
            .ok_or(ProjectError::ContextUnavailable)?;
        Ok(ProjectResponse::LandedFileRead { content, binding })
    }

    pub(in crate::project) async fn read_landed_attribution(
        bound: Option<BoundLanding>,
        cache: PathBuf,
        settings: UserSettings,
        request: AttributionRequest,
    ) -> Result<ProjectResponse, ProjectError> {
        let AttributionRequest {
            ticket_id,
            stage_number,
            path,
            snapshot,
            binding,
        } = request;
        let empty = || unattributed(&snapshot, stage_number);
        let Some(bound) = bound else {
            return Ok(unattributed_response(&snapshot, stage_number));
        };
        if binding.as_ref() != Some(&bound.binding) {
            return Ok(unattributed_response(&snapshot, stage_number));
        }
        let fallback = empty();
        let output_binding = bound.binding.clone();
        let runtime = Handle::current();
        let lines = spawn_blocking(move || {
            runtime.block_on(annotate(
                &settings,
                &cache,
                &bound,
                &ticket_id,
                stage_number,
                &path,
                &snapshot,
            ))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(fallback);
        Ok(ProjectResponse::LandedAttributionRead {
            lines,
            binding: Some(output_binding),
        })
    }

    pub(in crate::project) async fn landed_file_binding(
        &self,
        ticket_id: &TicketId,
        stage_number: u32,
    ) -> Option<BoundLanding> {
        let db = open_local_db(&self.config_dir).await.ok()?;
        let connection = connect_database(&db).await.ok()?;
        let mut rows = connection
            .query(STAGE_EXECUTION, (ticket_id.0.as_str(), i64::from(stage_number)))
            .await
            .ok()?;
        let row = rows.next().await.ok()??;
        let flow = FlowId(Uuid::parse_str(row.get::<Option<String>>(0).ok()?.as_deref()?).ok()?);
        let execution = FlowExecutionId(Uuid::parse_str(row.get::<Option<String>>(1).ok()?.as_deref()?).ok()?);
        drop(rows);
        let mut rows = connection
            .query(ASSOCIATION, (ticket_id.0.as_str(), i64::from(stage_number)))
            .await
            .ok()?;
        let row = rows.next().await.ok()??;
        let associated: String = row.get(0).ok()?;
        let landed: String = row.get(1).ok()?;
        let head: Option<String> = row.get(2).ok()?;
        let base: String = row.get(3).ok()?;
        let head = current_head(&execution.to_string(), &associated, head)?;
        drop(rows);
        let ProjectLandingState::Landed { landing } = JobRecordStore::new(&self.config_dir)
            .read_landing(flow, execution)
            .await
            .ok()?
        else {
            return None;
        };
        if landing
            .work
            .as_ref()
            .is_none_or(|work| work.state != landed)
        {
            return None;
        }
        let intent = WorkspaceIntent::load(&self.config_dir, flow).await.ok()??;
        if intent.user_folder().is_some() {
            return None;
        }
        let project_id = intent.project_id?;
        let project = self.load_project(&project_id.0).await.ok()??;
        let root = project.local_root().ok()?.to_path_buf();
        Some(BoundLanding {
            root,
            binding: LandedSnapshotBinding {
                execution_id: execution,
                landed_commit_id: landed,
            },
            head,
            base,
        })
    }
}

fn current_head(current: &str, associated: &str, head: Option<String>) -> Option<String> {
    (current == associated).then_some(head).flatten()
}

fn unattributed(snapshot: &str, stage_number: u32) -> Vec<LandedLineAttribution> {
    snapshot
        .lines()
        .enumerate()
        .map(|(line, _)| LandedLineAttribution {
            line,
            stage_number,
            task_id: None,
        })
        .collect()
}

fn unattributed_response(snapshot: &str, stage_number: u32) -> ProjectResponse {
    ProjectResponse::LandedAttributionRead {
        lines: unattributed(snapshot, stage_number),
        binding: None,
    }
}

async fn annotate(
    settings: &UserSettings,
    cache: &Path,
    bound: &BoundLanding,
    ticket: &TicketId,
    stage: u32,
    path: &Path,
    snapshot: &str,
) -> Option<Vec<LandedLineAttribution>> {
    let landed = read_blob(&bound.root, &bound.binding.landed_commit_id, path)?;
    let lines = annotate_capture_tasks(
        settings,
        cache,
        CaptureHistory {
            root: &bound.root,
            head: &bound.head,
            base: &bound.base,
        },
        ticket,
        stage,
        path,
        &landed,
    )
    .await?;
    let landed_to_snapshot = matching_lines(landed.as_bytes(), snapshot.as_bytes());
    Some(
        landed_to_snapshot
            .into_iter()
            .enumerate()
            .map(|(line, index)| LandedLineAttribution {
                line,
                stage_number: stage,
                task_id: index
                    .and_then(|index| lines.get(index))
                    .and_then(|value| value.task_id.clone()),
            })
            .collect(),
    )
}

pub(in crate::project) struct CaptureHistory<'a> {
    pub(in crate::project) root: &'a Path,
    pub(in crate::project) head: &'a str,
    pub(in crate::project) base: &'a str,
}

/// Attribute target lines against one execution's recorded capture history.
pub(in crate::project) async fn annotate_capture_tasks(
    settings: &UserSettings,
    cache: &Path,
    history: CaptureHistory<'_>,
    ticket: &TicketId,
    stage: u32,
    path: &Path,
    target: &str,
) -> Option<Vec<LandedLineAttribution>> {
    let git_repo = gix::open(history.root).ok()?;
    let head = CommitId::try_from_hex(history.head)?;
    let base = CommitId::try_from_hex(history.base)?;
    let (_directory, repo, head_commit) = annotation_repo(settings, cache, git_repo.path(), &head).await?;
    let domain = ResolvedRevsetExpression::commit(head)
        .ancestors()
        .minus(&ResolvedRevsetExpression::commit(base).ancestors());
    let path = RepoPathBuf::from_relative_path(path).ok()?;
    let annotation = annotate_file(repo.as_ref(), &head_commit, &path, &domain).await?;
    let origins: Vec<_> = annotation
        .line_origins()
        .map(|(origin, _)| {
            let origin = origin.ok()?;
            let identity = decode_capture_description(origin.commit.description())?;
            if identity.ticket_id != ticket.0 || identity.stage_number != stage {
                return None;
            }
            Some(identity.task_id.0.to_string())
        })
        .collect();
    let head_to_target = matching_lines(annotation.text(), target.as_bytes());
    Some(
        head_to_target
            .into_iter()
            .enumerate()
            .map(|(line, origin)| LandedLineAttribution {
                line,
                stage_number: stage,
                task_id: origin.and_then(|index| origins.get(index).cloned().flatten()),
            })
            .collect(),
    )
}

/// Attributes each line in a commit over the requested history domain.
pub(in crate::project) async fn annotate_file(
    repo: &dyn Repo,
    commit: &Commit,
    path: &RepoPathBuf,
    domain: &Arc<ResolvedRevsetExpression>,
) -> Option<FileAnnotation> {
    let mut annotator = FileAnnotator::from_commit(commit, path).await.ok()?;
    annotator.compute(repo, domain).await.ok()?;
    Some(annotator.to_annotation())
}

/// Opens an isolated temporary jj view over an existing Git commit.
pub(in crate::project) async fn annotation_repo(
    settings: &UserSettings,
    cache: &Path,
    git_dir: &Path,
    head: &CommitId,
) -> Option<(TempDir, Arc<ReadonlyRepo>, Commit)> {
    create_dir_all(cache).ok()?;
    let directory = tempdir_in(cache).ok()?;
    let (_workspace, repo) = Workspace::init_external_git(settings, directory.path(), WorkspaceName::DEFAULT, git_dir)
        .await
        .ok()?;
    git::get_git_backend(repo.store())
        .ok()?
        .import_head_commits([head])
        .ok()?;
    let mut tx = repo.start_transaction();
    let head_commit = tx.repo().store().get_commit_async(head).await.ok()?;
    tx.repo_mut().add_head(&head_commit).await.ok()?;
    tx.repo_mut().rebase_descendants().await.ok()?;
    let repo = tx.commit("load task history for attribution").await.ok()?;
    Some((directory, repo, head_commit))
}

fn read_blob(root: &Path, commit: &str, path: &Path) -> Option<String> {
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        || !supported_root(root)
    {
        return None;
    }
    let repo = gix::open::Options::isolated().open(root).ok()?;
    let id = gix::ObjectId::from_hex(commit.as_bytes()).ok()?;
    let tree = repo.find_commit(id).ok()?.tree().ok()?;
    let entry = tree.lookup_entry_by_path(path).ok()??;
    if !matches!(entry.mode().kind(), EntryKind::Blob | EntryKind::BlobExecutable) {
        return None;
    }
    String::from_utf8(entry.object().ok()?.data.clone()).ok()
}

/// Maps unchanged snapshot lines to their positions in the landed file.
pub(in crate::project) fn matching_lines(landed: &[u8], snapshot: &[u8]) -> Vec<Option<usize>> {
    let mut landed_line = 0;
    let mut result = Vec::new();
    for hunk in ContentDiff::by_line([landed, snapshot]).hunks() {
        let landed_count = hunk.contents[0]
            .split_inclusive(|byte| *byte == b'\n')
            .count();
        let snapshot_count = hunk.contents[1]
            .split_inclusive(|byte| *byte == b'\n')
            .count();
        match hunk.kind {
            DiffHunkKind::Matching => result.extend((0..snapshot_count).map(|offset| Some(landed_line + offset))),
            DiffHunkKind::Different => result.extend((0..snapshot_count).map(|_| None)),
        }
        landed_line += landed_count;
    }
    result
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use aves::flow::{FlowExecutionId, FlowId};
    use jj_lib::backend::CommitId;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use uuid::Uuid;

    use crate::project::types::LandedSnapshotBinding;
    use crate::project::workspace::RootStore;
    use crate::project::workspace::hook_landing::build_capture_landing;
    use crate::project::workspace::jj::takeoff;
    use crate::project::workspace::task_capture::{CaptureIdentity, CaptureOutcome, capture_files};
    use crate::ticket::TicketId;

    use super::{BoundLanding, EntryKind, annotate, current_head, matching_lines, read_blob, unattributed_response};
    use crate::project::messages::ProjectResponse;

    fn settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config_and_home_dir(config, None).unwrap()
    }

    #[tokio::test]
    async fn capture_history_attributes_after_release_without_a_task_history_branch() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let mount = temp.path().join("execution");
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&mount).unwrap();
        let git = gix::init(&project).unwrap();
        let blob = git.write_blob(b"base\n").unwrap().detach();
        let mut tree = git
            .edit_tree(gix::ObjectId::empty_tree(git.object_hash()))
            .unwrap();
        tree.upsert("file", EntryKind::Blob, blob).unwrap();
        let tree = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        let base = git
            .commit_as(
                signature,
                signature,
                "HEAD",
                "base",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let ticket = TicketId(Uuid::new_v4().to_string());
        let root = RootStore::record(flow, execution, &project, &mount, None, base.clone(), false).unwrap();
        let setup = root.clone();
        let base_id = CommitId::try_from_hex(&base).unwrap();
        tokio::task::spawn_blocking(move || {
            takeoff(&settings(), &setup.project_root, &setup.mount_point, base_id, &[])
        })
        .await
        .unwrap()
        .unwrap();
        let first_task = Uuid::new_v4().to_string();
        let second_task = Uuid::new_v4().to_string();
        let identity = |task_id: String| CaptureIdentity {
            ticket_id: ticket.0.clone(),
            stage_number: 1,
            task_id,
            subject: "work".into(),
            owners: vec![],
            completer: None,
        };
        std::fs::write(mount.join("file"), "first\nbase\n").unwrap();
        let first_root = root.clone();
        let first_identity = identity(first_task.clone());
        let CaptureOutcome::Captured(first) = tokio::task::spawn_blocking(move || {
            capture_files(
                &settings(),
                &first_root,
                None,
                &[PathBuf::from("file")],
                &first_identity,
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("first edit should be captured");
        };
        std::fs::write(mount.join("file"), "first\nsecond\n").unwrap();
        let second_root = root.clone();
        let second_identity = identity(second_task.clone());
        let CaptureOutcome::Captured(head) = tokio::task::spawn_blocking(move || {
            capture_files(
                &settings(),
                &second_root,
                Some(&first),
                &[PathBuf::from("file")],
                &second_identity,
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("second edit should be captured");
        };
        let landing_mount = mount.clone();
        let landing_base = base.clone();
        let landing_head = head.clone();
        let runtime = tokio::runtime::Handle::current();
        let landing = tokio::task::spawn_blocking(move || {
            runtime.block_on(build_capture_landing(
                &settings(),
                &landing_mount,
                &landing_base,
                &landing_head,
                None,
            ))
        })
        .await
        .unwrap()
        .unwrap();
        std::fs::remove_dir_all(&mount).unwrap();
        let bound = BoundLanding {
            root: project,
            binding: LandedSnapshotBinding {
                execution_id: execution,
                landed_commit_id: landing.commit_id().hex(),
            },
            head,
            base,
        };
        let worker_bound = bound.clone();
        let worker_ticket = ticket.clone();
        let worker_cache = cache.clone();
        let runtime = tokio::runtime::Handle::current();
        let lines = tokio::task::spawn_blocking(move || {
            runtime.block_on(annotate(
                &settings(),
                &worker_cache,
                &worker_bound,
                &worker_ticket,
                1,
                Path::new("file"),
                "first\nsecond\n",
            ))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|line| line.task_id.as_deref())
                .collect::<Vec<_>>(),
            [Some(first_task.as_str()), Some(second_task.as_str())]
        );
        let worker_bound = bound.clone();
        let worker_ticket = ticket.clone();
        let worker_cache = cache.clone();
        let runtime = tokio::runtime::Handle::current();
        let edited = tokio::task::spawn_blocking(move || {
            runtime.block_on(annotate(
                &settings(),
                &worker_cache,
                &worker_bound,
                &worker_ticket,
                1,
                Path::new("file"),
                "first\nedited\n",
            ))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            edited
                .iter()
                .map(|line| line.task_id.as_deref())
                .collect::<Vec<_>>(),
            [Some(first_task.as_str()), None]
        );
        assert_eq!(matching_lines(b"first\nsecond\n", b"first\nedited\n"), [Some(0), None]);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
        for head in [
            current_head("new", "old", Some(bound.head.clone())),
            current_head("run", "run", None),
        ] {
            assert!(head.is_none());
            let ProjectResponse::LandedAttributionRead { lines, binding } = unattributed_response("first\nsecond\n", 1)
            else {
                panic!("wrong response")
            };
            assert_eq!(binding, None);
            assert_eq!(lines.len(), 2);
            assert!(lines.iter().all(|line| line.task_id.is_none()));
        }
    }

    #[test]
    fn stale_execution_and_empty_capture_have_no_head() {
        assert_eq!(current_head("new", "old", Some("head".into())), None);
        assert_eq!(current_head("run", "run", None), None);
        assert_eq!(current_head("run", "run", Some("head".into())).as_deref(), Some("head"));
    }

    #[test]
    fn reads_the_committed_blob_not_the_working_copy() {
        let directory = tempfile::tempdir().unwrap();
        let repo = gix::init(directory.path()).unwrap();
        let blob = repo.write_blob(b"landed\n").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("file", EntryKind::Blob, blob).unwrap();
        let tree = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        let commit = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "landed",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        std::fs::write(directory.path().join("file"), "edited\n").unwrap();
        assert_eq!(
            read_blob(directory.path(), &commit, Path::new("file")).as_deref(),
            Some("landed\n")
        );
        assert_eq!(read_blob(directory.path(), &commit, Path::new("../file")), None);
        assert_eq!(read_blob(directory.path(), &commit, Path::new("missing")), None);
    }

    #[test]
    fn only_unchanged_lines_map_to_the_landing() {
        assert_eq!(
            matching_lines(b"one\ntwo\nthree\n", b"one\ninserted\ntwo\nchanged\n"),
            [Some(0), None, Some(1), None],
        );
    }

    #[test]
    fn empty_and_unterminated_lines_are_handled() {
        assert!(matching_lines(b"", b"").is_empty());
        assert_eq!(matching_lines(b"first\nlast", b"last"), [Some(1)]);
        assert_eq!(matching_lines(b"last\n", b"last"), [None]);
    }
}
