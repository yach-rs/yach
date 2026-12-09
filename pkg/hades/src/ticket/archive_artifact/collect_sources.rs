//! Preserved-source collection.

use std::collections::HashMap;
use std::path::Path;

use super::artifact::{AcceptedTree, Availability, BuildLogs, BuildRow, PatchSeries, PatchSeriesRow, TreeFile};
use crate::project::workspace::{PreservedKind, StagedItem, StagedValue, WorkspaceError, read_preserved};

/// Preserved rows are returned only when every indexed capture has settled.
pub(super) struct PreservedSources {
    pub(super) patches: Vec<PatchSeriesRow>,
    pub(super) accepted_tree: Option<Availability<AcceptedTree>>,
}

/// A pending source returns `None`, so callers can defer the artifact write.
pub(super) async fn collect(
    root: &Path,
    ticket: &str,
    builds: &mut [BuildRow],
) -> Result<Option<PreservedSources>, WorkspaceError> {
    project(read_preserved(root, ticket).await?, builds)
}

fn project(items: Vec<StagedItem>, builds: &mut [BuildRow]) -> Result<Option<PreservedSources>, WorkspaceError> {
    if items
        .iter()
        .any(|item| matches!(&item.value, StagedValue::Pending))
    {
        return Ok(None);
    }
    let mut patches = Vec::new();
    let mut tree = None;
    let mut logs = HashMap::new();
    for item in items {
        match (item.kind, item.value) {
            (PreservedKind::Patches, value) => {
                let stage = item
                    .stage
                    .and_then(|stage| u32::try_from(stage).ok())
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
                let series = match value {
                    StagedValue::Patches { base, patches } => Availability::Present(PatchSeries {
                        replay_base: base,
                        patches,
                    }),
                    StagedValue::Absent(reason) => Availability::Absent { reason },
                    _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
                };
                patches.push(PatchSeriesRow {
                    stage,
                    execution_id: item.id,
                    series,
                });
            }
            (PreservedKind::Logs, value) => {
                let value = match value {
                    StagedValue::Logs { stdout, stderr } => Availability::Present(BuildLogs { stdout, stderr }),
                    StagedValue::Absent(reason) => Availability::Absent { reason },
                    _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
                };
                if logs.insert(item.id, value).is_some() {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                }
            }
            (PreservedKind::Tree, value) => {
                if tree.is_some() {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                }
                tree = Some(match value {
                    StagedValue::Tree { commit, files } => Availability::Present(AcceptedTree {
                        commit_id: commit,
                        files: files
                            .into_iter()
                            .map(|file| TreeFile {
                                path: file.path,
                                mode: file.mode,
                                bytes: file.bytes,
                            })
                            .collect(),
                    }),
                    StagedValue::Absent(reason) => Availability::Absent { reason },
                    _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
                });
            }
        }
    }
    for build in builds {
        build.logs = Some(
            logs.remove(&build.id)
                .unwrap_or_else(|| Availability::Absent {
                    reason: "source_unavailable".into(),
                }),
        );
    }
    Ok(Some(PreservedSources {
        patches,
        accepted_tree: tree,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(id: &str) -> BuildRow {
        BuildRow {
            id: id.into(),
            stage: Some(1),
            name: "build".into(),
            outcome: "passed".into(),
            exit_code: Some(0),
            started_at: 1,
            finished_at: 2,
            logs: None,
        }
    }

    #[test]
    fn joins_logs_and_preserves_absence_and_patches() {
        let items = vec![
            StagedItem {
                id: "run".into(),
                stage: Some(1),
                kind: PreservedKind::Logs,
                value: StagedValue::Logs {
                    stdout: Some(vec![0, 255]),
                    stderr: None,
                },
            },
            StagedItem {
                id: "execution".into(),
                stage: Some(1),
                kind: PreservedKind::Patches,
                value: StagedValue::Patches {
                    base: "base".into(),
                    patches: vec![b"first".to_vec(), b"second".to_vec()],
                },
            },
            StagedItem {
                id: "tree".into(),
                stage: Some(1),
                kind: PreservedKind::Tree,
                value: StagedValue::Absent("missing".into()),
            },
        ];
        let mut builds = [build("run"), build("missing")];
        let sources = project(items, &mut builds).unwrap().unwrap();
        assert!(
            matches!(&builds[0].logs, Some(Availability::Present(logs)) if logs.stdout.as_deref() == Some(&[0, 255][..]))
        );
        assert!(matches!(&builds[1].logs, Some(Availability::Absent { .. })));
        assert!(
            matches!(&sources.patches[0].series, Availability::Present(series) if series.replay_base == "base" && series.patches.len() == 2)
        );
        assert!(matches!(sources.accepted_tree, Some(Availability::Absent { .. })));
    }

    #[test]
    fn pending_defers_without_changing_builds() {
        let mut builds = [build("run")];
        let items = vec![StagedItem {
            id: "run".into(),
            stage: None,
            kind: PreservedKind::Logs,
            value: StagedValue::Pending,
        }];
        assert!(project(items, &mut builds).unwrap().is_none());
        assert!(builds[0].logs.is_none());
    }

    #[test]
    fn accepted_tree_is_retained_and_multiple_trees_rejected() {
        let make_tree = |id: &str| StagedItem {
            id: id.into(),
            stage: Some(1),
            kind: PreservedKind::Tree,
            value: StagedValue::Tree {
                commit: id.into(),
                files: vec![],
            },
        };
        let sources = project(vec![make_tree("commit")], &mut [])
            .unwrap()
            .unwrap();
        assert!(matches!(sources.accepted_tree, Some(Availability::Present(tree)) if tree.commit_id == "commit"));
        assert!(project(vec![make_tree("one"), make_tree("two")], &mut []).is_err());
    }
}
