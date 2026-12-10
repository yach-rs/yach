//! Local, non-overwriting project and ticket-history transfer primitives.

use std::collections::HashMap;
use std::path::PathBuf;

use aves::auth::MachineIssuerId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};

use crate::ticket::{
    ExportTicketHistoryInput, ImportTicketHistoryInput, ProjectId, TicketHistoryExportedOutput,
    TicketHistoryImportOutcome, TicketHistoryRecord, TicketId,
};
use crate::utils::database::open_local_db;

use super::actor::{INSERT_COMPARISON_BASE_SQL, REGISTER_KNOWN_PROJECT_SQL, UPSERT_LOCAL_BINDING_SQL};
use super::types::{HandedOverProjectRoot, KnownTransferProject, ProjectError, created_at};

const LIST_KNOWN: &str = include_str!("queries/list_known_transfer_projects.sql");
const MAX_PROJECTS: usize = 2_000;
const MAX_TICKETS: usize = 2_000;

type TransferProject = KnownTransferProject;

#[cfg(test)]
pub(super) type TestListGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<Vec<KnownTransferProject>>,
);

impl super::actor::Actor {
    /// List ordinary project identities and their ticket counts without local bindings.
    pub(super) async fn list_known_transfer_projects(&self) -> Result<super::messages::ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_KNOWN, ()).await?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next().await? {
            if projects.len() == MAX_PROJECTS {
                return Err(ProjectError::TaskDataInvalid);
            }
            let count: i64 = row.get(2)?;
            projects.push(KnownTransferProject {
                id: row.get(0)?,
                name: row.get(1)?,
                ticket_count: u64::try_from(count).map_err(|_| ProjectError::TaskDataInvalid)?,
            });
        }
        Ok(super::messages::ProjectResponse::KnownProjectsListed { projects })
    }

    /// Read the confirmed same-user peer's portable project list.
    pub(super) async fn known_projects(&self, peer: MachineIssuerId) -> Result<Vec<TransferProject>, ProjectError> {
        #[cfg(test)]
        let list_gate = self.profile_list_gate.lock().unwrap().take();
        #[cfg(test)]
        if let Some((started, reply)) = list_gate {
            let _ = started.send(());
            return reply.await.map_err(|_| ProjectError::PairingFailed);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(super::machine_ops::READ_PAIRING_INTENT_SQL, (peer.to_string(),))
            .await?;
        let allowed = match rows.next().await? {
            Some(row) => {
                row.get::<String>(0)? == "same_user" && row.get::<i64>(1)? == 1 && row.get::<String>(2)? == "complete"
            }
            None => false,
        };
        if !allowed {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let status = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .status;
        if !status
            .peers
            .admitted_remote_machines
            .iter()
            .any(|id| id == &peer.to_string())
        {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let client = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::PairingFailed)?;
        let output: KnownProjectsOutput = client
            .call(peer, "listKnownProjects", serde_json::json!({}))
            .await
            .map_err(|_| ProjectError::PairingFailed)?;
        if output.projects.len() > MAX_PROJECTS {
            return Err(ProjectError::TaskDataInvalid);
        }
        Ok(output.projects)
    }

    /// Import only explicitly mapped projects, independently reporting failures.
    pub(super) async fn import_projects(
        &self,
        peer: MachineIssuerId,
        mappings: Vec<ProjectMapping>,
    ) -> Result<Vec<ProjectImportEntry>, ProjectError> {
        let projects = self.known_projects(peer.clone()).await?;
        let mut entries = Vec::with_capacity(projects.len());
        for project in projects {
            let mapping = mappings
                .iter()
                .find(|mapping| mapping.project_id == project.id)
                .cloned();
            if !matches!(
                mapping.as_ref().map(|mapping| &mapping.decision),
                Some(ProjectDecision::Map { .. })
            ) {
                entries.push(ProjectImportEntry {
                    project_id: project.id,
                    outcome: ProjectImportOutcome::Declined,
                    tickets: TicketImportCounts::default(),
                });
                continue;
            }
            match self.fetch_ticket_history(peer.clone(), &project.id).await {
                Ok(records) => entries.extend(
                    import_project_batch(self, vec![(project, records)], vec![mapping.expect("mapped choice")]).await,
                ),
                Err(_) => entries.push(ProjectImportEntry {
                    project_id: project.id,
                    outcome: ProjectImportOutcome::Failed {
                        reason: crate::labels::pairing::PROJECT_IMPORT_FAILED.to_owned(),
                    },
                    tickets: TicketImportCounts::default(),
                }),
            }
        }
        Ok(entries)
    }

    async fn fetch_ticket_history(
        &self,
        peer: MachineIssuerId,
        project_id: &str,
    ) -> Result<Vec<TicketHistoryRecord>, ProjectError> {
        let client = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::PairingFailed)?;
        collect_history(project_id, |after| {
            let peer = peer.clone();
            let input = ExportTicketHistoryInput {
                project_id: ProjectId(project_id.to_owned()),
                after,
                limit: 100,
            };
            async move {
                client
                    .call_ticket(peer, "exportTicketHistory", input)
                    .await
                    .map_err(|_| ProjectError::PairingFailed)
            }
        })
        .await
    }
}

async fn collect_history<F, Fut>(project_id: &str, mut read: F) -> Result<Vec<TicketHistoryRecord>, ProjectError>
where
    F: FnMut(Option<TicketId>) -> Fut,
    Fut: std::future::Future<Output = Result<TicketHistoryExportedOutput, ProjectError>>,
{
    let mut records = Vec::new();
    let mut after: Option<TicketId> = None;
    loop {
        let page = read(after.clone()).await?;
        if page.records.len() > 100
            || records.len() + page.records.len() > MAX_TICKETS
            || page
                .records
                .iter()
                .any(|record| record.project_id.0 != project_id)
            || (page.next.is_some() && page.records.is_empty())
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        records.extend(page.records);
        match page.next {
            None => return Ok(records),
            Some(next) if cursor_advances(after.as_ref(), &next) && records.len() < MAX_TICKETS => after = Some(next),
            Some(_) => return Err(ProjectError::TaskDataInvalid),
        }
    }
}

#[derive(Deserialize)]
struct KnownProjectsOutput {
    projects: Vec<TransferProject>,
}

fn cursor_advances(previous: Option<&TicketId>, next: &TicketId) -> bool {
    previous.is_none_or(|previous| next.0 > previous.0)
}

/// The user's explicit choice for one project.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectMapping {
    pub project_id: String,
    pub decision: ProjectDecision,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectDecision {
    Map { folder: PathBuf },
    Decline,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, specta::Type, schemars::JsonSchema)]
pub enum ProjectImportOutcome {
    Imported,
    AlreadyPresent,
    Failed { reason: String },
    Declined,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, specta::Type, schemars::JsonSchema)]
pub struct TicketImportCounts {
    pub imported: usize,
    pub already_present: usize,
    pub rejected: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectImportEntry {
    pub project_id: String,
    pub outcome: ProjectImportOutcome,
    pub tickets: TicketImportCounts,
}

/// Inserts the original identity and the explicitly handed-over root atomically.
async fn insert_project(
    root: &std::path::Path,
    project: &TransferProject,
    folder: &std::path::Path,
) -> Result<(), ProjectError> {
    let (folder, _) = HandedOverProjectRoot::validate(folder)?;
    let path = folder
        .path()
        .to_str()
        .ok_or(ProjectError::InvalidRootEncoding)?;
    if project.id.trim().is_empty() || project.name.trim().is_empty() {
        return Err(ProjectError::NameRequired);
    }
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    transaction
        .execute(
            REGISTER_KNOWN_PROJECT_SQL,
            (
                project.id.as_str(),
                project.name.trim(),
                created_at()?,
                "user_repository",
            ),
        )
        .await?;
    transaction
        .execute(UPSERT_LOCAL_BINDING_SQL, (project.id.as_str(), path))
        .await?;
    transaction
        .execute(
            INSERT_COMPARISON_BASE_SQL,
            (project.id.as_str(), None::<&str>, "at_creation"),
        )
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// Imports an already-fetched project batch; the caller must authenticate and bound each peer read.
async fn import_project_batch(
    actor: &super::actor::Actor,
    projects: Vec<(TransferProject, Vec<TicketHistoryRecord>)>,
    mappings: Vec<ProjectMapping>,
) -> Vec<ProjectImportEntry> {
    let mut decisions: HashMap<_, _> = mappings
        .into_iter()
        .map(|mapping| (mapping.project_id, mapping.decision))
        .collect();
    let mut entries = Vec::with_capacity(projects.len());
    for (project, records) in projects {
        let mut entry = ProjectImportEntry {
            project_id: project.id.clone(),
            outcome: ProjectImportOutcome::Declined,
            tickets: TicketImportCounts::default(),
        };
        if let Some(ProjectDecision::Map { folder }) = decisions.remove(&project.id) {
            let result = async {
                if records
                    .iter()
                    .any(|record| record.project_id.0 != project.id)
                {
                    return Err(ProjectError::TicketProjectMismatch);
                }
                let outcome = if actor.load_project(&project.id).await?.is_some() {
                    ProjectImportOutcome::AlreadyPresent
                } else {
                    insert_project(&actor.config_dir, &project, &folder).await?;
                    actor.register_project_vault_best_effort(&project.id).await;
                    let _ = actor
                        .broadcasts
                        .send(super::messages::ProjectBroadcast::ProjectCreated {
                            project_id: project.id.clone(),
                        })
                        .await;
                    ProjectImportOutcome::Imported
                };
                let service = actor.tickets.get().ok_or(ProjectError::PairingFailed)?;
                let results = service
                    .import_ticket_history(ImportTicketHistoryInput { records })
                    .await?;
                for result in results.results {
                    match result.outcome {
                        TicketHistoryImportOutcome::Imported => entry.tickets.imported += 1,
                        TicketHistoryImportOutcome::AlreadyPresent => entry.tickets.already_present += 1,
                        TicketHistoryImportOutcome::Rejected(_) => entry.tickets.rejected += 1,
                    }
                }
                Ok(outcome)
            }
            .await;
            entry.outcome = result.unwrap_or_else(|_| ProjectImportOutcome::Failed {
                reason: crate::labels::pairing::PROJECT_IMPORT_FAILED.to_owned(),
            });
        }
        entries.push(entry);
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::{
        ProjectDecision, ProjectImportOutcome, ProjectMapping, TicketImportCounts, TransferProject, collect_history,
        cursor_advances, import_project_batch,
    };
    use crate::ticket::{
        CloseReason, ProjectId, TicketHistoryExportedOutput, TicketHistoryImportOutcome, TicketHistoryImportResult,
        TicketHistoryRecord, TicketId, TicketRequest, TicketRequestPayload, TicketResponse,
    };
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct MockVault;
    #[async_trait::async_trait]
    impl crate::project::vaults::VaultRegistry for MockVault {
        async fn register(&self, _: kea::RegisterVaultInput) -> Result<(), kea::KnowledgeError> {
            Ok(())
        }
        async fn unregister(&self, _: kea::UnregisterVaultInput) -> Result<(), kea::KnowledgeError> {
            Ok(())
        }
    }

    fn fixture(root: &std::path::Path) -> (crate::project::actor::Actor, mpsc::Receiver<TicketRequest>, MockBus) {
        let (sender, bus) = MockBus::new(16);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("history-test".into()));
        let (_, requests) = mpsc::channel(8);
        let (broadcasts, _) = mpsc::channel(8);
        let mut layer = ConfigLayer::empty(ConfigSource::User);
        layer.set_value("user.name", "Fixture").unwrap();
        layer
            .set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(layer);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let (ticket_service, ticket_requests) = crate::ticket::test_service_channel();
        let mut actor = crate::project::actor::Actor::new(
            crate::app::ProfileRoots::new(root.to_path_buf(), root.join("cache")),
            settings,
            requests,
            broadcasts,
            ServiceReader::from_published_test_service(ticket_service),
            context.clone(),
        );
        actor.vault_registry = Arc::new(MockVault);
        (actor, ticket_requests, bus)
    }

    fn project(id: &str) -> TransferProject {
        TransferProject {
            id: id.into(),
            name: "Original name".into(),
            ticket_count: 1,
        }
    }

    fn ticket(project_id: &str, id: &str) -> TicketHistoryRecord {
        TicketHistoryRecord {
            id: TicketId(id.into()),
            project_id: ProjectId(project_id.into()),
            title: "Ticket".into(),
            work_instruction: None,
            created_at: None,
            closed_at: Some(1),
            close_reason: CloseReason::Completed,
            stages: Vec::new(),
        }
    }

    #[tokio::test]
    async fn declined_and_unmapped_projects_do_not_write_or_contact_ticket_owner() {
        let root = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(root.path())
            .await
            .unwrap();
        let (actor, _requests, _bus) = fixture(root.path());
        let results = import_project_batch(
            &actor,
            vec![
                (project("declined"), vec![ticket("declined", "a")]),
                (project("unmapped"), vec![]),
            ],
            vec![ProjectMapping {
                project_id: "declined".into(),
                decision: ProjectDecision::Decline,
            }],
        )
        .await;
        assert_eq!(results.len(), 2);
        assert!(
            results
                .iter()
                .all(|entry| entry.outcome == ProjectImportOutcome::Declined)
        );
        assert!(actor.load_project("declined").await.unwrap().is_none());
        assert!(actor.load_project("unmapped").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn mapped_project_preserves_folder_and_retry_imports_tickets_without_replacing_it() {
        let root = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(root.path())
            .await
            .unwrap();
        let folder = root.path().join("selected");
        std::fs::create_dir(&folder).unwrap();
        gix::init(&folder).unwrap();
        let untouched = root.path().join("not-selected");
        std::fs::write(&untouched, b"untouched").unwrap();
        let (actor, mut requests, _bus) = fixture(root.path());
        let choices = vec![ProjectMapping {
            project_id: "original-id".into(),
            decision: ProjectDecision::Map { folder: folder.clone() },
        }];
        let work = async {
            let first = import_project_batch(
                &actor,
                vec![(project("original-id"), vec![ticket("original-id", "ticket-1")])],
                choices.clone(),
            )
            .await;
            let saved = actor.load_project("original-id").await.unwrap().unwrap();
            assert_eq!(saved.name, "Original name");
            assert_eq!(saved.local_root().unwrap(), std::fs::canonicalize(&folder).unwrap());
            let mut changed = project("original-id");
            changed.name = "Do not replace".into();
            let second = import_project_batch(
                &actor,
                vec![(changed, vec![ticket("original-id", "ticket-1")])],
                choices,
            )
            .await;
            assert_eq!(first[0].outcome, ProjectImportOutcome::Imported);
            assert_eq!(first[0].tickets.imported, 1);
            assert_eq!(second[0].outcome, ProjectImportOutcome::AlreadyPresent);
            assert_eq!(second[0].tickets.already_present, 1);
            let saved = actor.load_project("original-id").await.unwrap().unwrap();
            assert_eq!(saved.name, "Original name");
            assert_eq!(saved.local_root().unwrap(), std::fs::canonicalize(&folder).unwrap());
            assert_eq!(std::fs::read(&untouched).unwrap(), b"untouched");
        };
        let responder = async {
            for outcome in [
                TicketHistoryImportOutcome::Imported,
                TicketHistoryImportOutcome::AlreadyPresent,
            ] {
                let request = requests.recv().await.unwrap();
                let TicketRequestPayload::ImportTicketHistory { records } = request.payload else {
                    panic!("unexpected ticket request")
                };
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].id.0, "ticket-1");
                request
                    .reply_to
                    .send(Ok(TicketResponse::TicketHistoryImported {
                        results: vec![TicketHistoryImportResult {
                            ticket_id: records[0].id.clone(),
                            outcome,
                        }],
                    }))
                    .unwrap();
            }
        };
        tokio::join!(work, responder);
    }

    #[tokio::test]
    async fn history_reader_refuses_more_than_the_total_bound() {
        let mut calls = 0_u32;
        let result = collect_history("project", |after| {
            calls += 1;
            let call = calls;
            async move {
                assert_eq!(
                    after.map(|id| id.0),
                    (call > 1).then(|| (1000 + (call - 1) * 100 - 1).to_string())
                );
                let records = (0..100)
                    .map(|i| ticket("project", &(1000 + (call - 1) * 100 + i).to_string()))
                    .collect::<Vec<_>>();
                Ok(TicketHistoryExportedOutput {
                    records,
                    next: Some(TicketId((1000 + call * 100 - 1).to_string())),
                })
            }
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls, 20);
    }

    #[test]
    fn project_mapping_preserves_the_explicit_local_choice() {
        let mapping = ProjectMapping {
            project_id: "project-1".into(),
            decision: ProjectDecision::Map {
                folder: PathBuf::from("/chosen/project"),
            },
        };
        let wire = serde_json::to_vec(&mapping).unwrap();
        let decoded: ProjectMapping = serde_json::from_slice(&wire).unwrap();
        assert_eq!(decoded.project_id, "project-1");
        assert!(
            matches!(decoded.decision, ProjectDecision::Map { folder } if folder == PathBuf::from("/chosen/project"))
        );
    }

    #[test]
    fn project_metadata_contains_no_machine_folder() {
        let project = TransferProject {
            id: "project-1".into(),
            name: "Example".into(),
            ticket_count: 3,
        };
        let value = serde_json::to_value(project).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 3);
        assert_eq!(value["ticket_count"], 3);
    }

    #[test]
    fn import_summary_round_trips_counts_and_status() {
        let counts = TicketImportCounts {
            imported: 2,
            already_present: 1,
            rejected: 1,
        };
        let wire = serde_json::to_vec(&counts).unwrap();
        assert_eq!(serde_json::from_slice::<TicketImportCounts>(&wire).unwrap(), counts);
        let status = ProjectImportOutcome::AlreadyPresent;
        assert_eq!(
            serde_json::from_slice::<ProjectImportOutcome>(&serde_json::to_vec(&status).unwrap()).unwrap(),
            status
        );
    }

    #[test]
    fn pagination_rejects_repeated_and_backwards_cursors() {
        let previous = TicketId("b".into());
        assert!(cursor_advances(None, &previous));
        assert!(cursor_advances(Some(&previous), &TicketId("c".into())));
        assert!(!cursor_advances(Some(&previous), &previous));
        assert!(!cursor_advances(Some(&previous), &TicketId("a".into())));
    }
}
