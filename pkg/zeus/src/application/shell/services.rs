use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use aves_utils::SubscriptionSudoService;
use corv::{
    DebateOperatorService, DiscussConfigOption, DiscussProviderConfigSudoService, DiscussStreamingService,
    discuss_operation_descriptors_with_root_error,
};
use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use serde_json::{Value, from_value, json};
use tokio::{
    runtime::Handle,
    sync::{broadcast, watch},
    task::spawn_blocking,
};

use crate::chat::voice_service::VoiceServices;
use crate::components::file_reader::{Document, DocumentError, ReaderDocument, ReaderInputs};
use crate::components::file_viewer::{
    ArchivedEntry, AttributionLoad, FileLoad, FileSnapshot, FileSource, ReceivedEntry,
};
use crate::components::reading_settings::ReadingSettingsInputs;
use crate::components::vault_search::SearchVault;
use crate::settings::store::{ReaderScope, save_reader_settings};
use crate::settings::{ApplicationSettings, KeyboardShortcuts};
use crate::utils::vault_docs::{merged_vault_search, vault_document};
use hades::app::{ProfileRoots, YachBackend, discuss_context_operation};
use hades::documents::{ReadTicketDocumentVersionsInput, dispatch_read_ticket_document_versions};
use hades::enclave::EnclaveManagementService;
use hades::gate::GateSudoService;
use hades::project::{
    BlameSource, RepositoryEntry, RepositoryTextError, blame, read_confined_file, read_repository_text,
    repository_directory as list_repository_directory, repository_tree as walk_repository_tree,
};
use hades::project::{
    ListWorkbooksInput, ProjectSudoService, ReadLandedAttributionInput, ReadLandedFileInput, ReadReceivedChangeInput,
    ReadWorkLocationInput, ResolveWorkbooksInput, Workbook, WorkbookLevel, dispatch_list_workbooks,
    dispatch_read_received_change, dispatch_resolve_workbooks,
};
use hades::reviews::ReviewSudoService;
use hades::tasks::TaskSudoService;
use hades::ticket::{
    ArchivedLogAvailability, ArchivedTicketRead, ReadArchivedTicketInput, TicketId, TicketSudoService,
};
use hades::user::{UserSudoService, WorkshopRoom};
use hades::utils::credentials::{CredentialOwner, CredentialSupplyState};
use hades::utils::error::YachError;
use hades::utils::events::YachBroadcast;
use hades::workshop::{
    LinkRow, LinkedStageSet, ListLinkedStageDefinitionsInput, ListWorkshopLinksInput, WorkshopSudoService,
    dispatch_list_linked_stage_definitions, dispatch_list_workshop_links,
};
use hermes::{DiscussBridge, GlobalUnit, PeerProof, Scope, Store};
use kea::{KnowledgeConfig, KnowledgeError};
use {
    crate::settings::store::AppearanceSettings,
    crate::settings::store::AssistantReadingSettings,
    crate::settings::store::ConfigWatches,
    crate::settings::store::KeybindingOverridesSettings,
    crate::settings::store::NotificationRouteSettings,
    crate::settings::store::ShellStateSettings,
    crate::settings::store::{MachineNameSettings, ReaderWatches, TerminalSettings},
};
use {crate::utils::bus_watch::watch_bridge_with, crate::utils::bus_watch::watch_bus};

use super::last_view::{UserInterfaceStatePersistence, UserInterfaceStateWriter};

use super::view::YachUserInterface;

pub(crate) type SettingsSurfaceClose = Box<dyn Fn(&mut Window, &mut App)>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderConfig {
    pub(crate) options_discovered: bool,
    pub(crate) options: Vec<DiscussConfigOption>,
    pub(crate) defaults: BTreeMap<String, String>,
    pub(crate) agent_config_option_id: Option<String>,
}

#[derive(serde::Deserialize)]
struct ProviderConfigReply {
    config: ProviderConfig,
}

/// Reads cached options, optionally refreshing first or when discovery is missing.
pub(crate) async fn provider_config(
    bus: BusRpcContext,
    provider: &str,
    refresh_first: bool,
    refresh_if_undiscovered: bool,
) -> Result<ProviderConfig, ()> {
    let request = json!({"providerName": provider});
    if refresh_first {
        provider_call(bus.clone(), "discuss.refreshProviderConfig", request.clone()).await?;
    }
    let read = |value: Value| {
        serde_json::from_value::<ProviderConfigReply>(value)
            .map(|reply| reply.config)
            .map_err(|_| ())
    };
    let config = read(provider_call(bus.clone(), "discuss.getProviderConfig", request.clone()).await?)?;
    if refresh_if_undiscovered && !config.options_discovered {
        provider_call(bus.clone(), "discuss.refreshProviderConfig", request.clone()).await?;
        return read(provider_call(bus, "discuss.getProviderConfig", request).await?);
    }
    Ok(config)
}

async fn provider_call(bus: BusRpcContext, operation: &str, input: Value) -> Result<Value, ()> {
    let descriptor = discuss_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .find(|descriptor| descriptor.qualified_operation == operation)
        .ok_or(())?;
    (descriptor.dispatch)(bus, input).await.map_err(|_| ())
}

/// Builds the scope-specific live settings and serialized-save callback for a reader.
pub(crate) fn reader_settings(domains: &DomainServices, scope: ReaderScope) -> ReadingSettingsInputs {
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    ReadingSettingsInputs {
        watch: domains.readers.watch(scope),
        save: Rc::new(move |settings| {
            let requests = requests.clone();
            runtime.spawn(async move {
                save_reader_settings(&requests, scope, &settings)
                    .await
                    .map_err(|_| ())
            })
        }),
    }
}

/// Builds the confined document and blame loaders used by a file reader.
pub(crate) fn reader_inputs(domains: DomainServices, scope: ReaderScope) -> ReaderInputs {
    let settings = reader_settings(&domains, scope);
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    let document = Rc::new(move |source| {
        let requests = requests.clone();
        match source {
            ReaderDocument::Vault { vault, path, .. } => runtime.spawn(async move {
                match vault_document(&requests, vault, path).await {
                    Ok(doc) => Ok(Document {
                        title: doc.title,
                        text: doc.content,
                        frontmatter: Some(doc.frontmatter),
                    }),
                    Err(KnowledgeError::VaultNotRegistered { .. } | KnowledgeError::VaultUnavailable { .. }) => {
                        Err(DocumentError::Unavailable)
                    }
                    Err(_) => Err(DocumentError::Failed),
                }
            }),
            ReaderDocument::Repository { root, path, .. } => {
                let title = Path::new(&path)
                    .file_name()
                    .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
                runtime.spawn_blocking(move || {
                    let text = read_repository_file(&root, &path)?;
                    Ok(Document {
                        title,
                        text,
                        frontmatter: None,
                    })
                })
            }
        }
    });
    let requests = domains.requests.clone();
    let runtime = domains.runtime.clone();
    let cache = domains.roots.cache_dir().to_path_buf();
    let data = domains.roots.data_dir().to_path_buf();
    let blame = Rc::new(move |source, path| {
        let requests = requests.clone();
        let cache = cache.clone();
        let data = data.clone();
        runtime.spawn(async move {
            let root = match source {
                BlameSource::Project { root } => root,
                BlameSource::Personal => {
                    let output = dispatch_get_config_section(
                        &requests,
                        GetConfigSectionInput {
                            section: "knowledge".to_owned(),
                        },
                    )
                    .await
                    .map_err(|_| ())?;
                    let config: KnowledgeConfig = from_value(output.value).map_err(|_| ())?;
                    config.root.unwrap_or_else(|| data.join("knowledge"))
                }
            };
            spawn_blocking(move || blame(&root, Path::new(&path), &cache).map_err(|_| ()))
                .await
                .map_err(|_| ())?
        })
    });
    ReaderInputs {
        document,
        blame,
        settings,
    }
}

/// Walk a project root on the runtime's blocking pool.
pub(crate) async fn repository_tree(root: PathBuf, vault: Option<PathBuf>) -> Result<(Vec<RepositoryEntry>, bool), ()> {
    spawn_blocking(move || walk_repository_tree(&root, vault.as_deref()).map_err(|_| ()))
        .await
        .map_err(|_| ())?
}

/// Read one repository directory on the runtime's blocking pool.
pub(crate) async fn repository_directory(
    root: PathBuf,
    folder: PathBuf,
    vault: Option<PathBuf>,
) -> Result<Vec<RepositoryEntry>, ()> {
    spawn_blocking(move || list_repository_directory(&root, &folder, vault.as_deref()).map_err(|_| ()))
        .await
        .map_err(|_| ())?
}

/// Read bounded, confined repository text.
fn read_repository_file(root: &Path, path: &str) -> Result<String, DocumentError> {
    let bytes = read_repository_text(root, Path::new(path)).map_err(|error| match error {
        RepositoryTextError::Oversized => DocumentError::Oversized,
        RepositoryTextError::Project(_) => DocumentError::Failed,
    })?;
    String::from_utf8(bytes).map_err(|_| DocumentError::Failed)
}

#[cfg(test)]
mod repository_reader_tests {
    use super::{DocumentError, read_repository_file};
    use hades::project::TEXT_LIMIT;

    #[test]
    fn confined_reader_enforces_text_limit() {
        let root = std::env::temp_dir().join(format!(
            "yach-reader-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        for name in ["readme.md", "source.rs"] {
            std::fs::write(root.join(name), "hello").unwrap();
            assert_eq!(read_repository_file(&root, name).unwrap(), "hello");
        }
        std::fs::write(root.join("limit"), vec![b'a'; TEXT_LIMIT as usize]).unwrap();
        assert_eq!(read_repository_file(&root, "limit").unwrap().len(), TEXT_LIMIT as usize);
        std::fs::write(root.join("limit"), vec![b'a'; TEXT_LIMIT as usize + 1]).unwrap();
        assert!(matches!(
            read_repository_file(&root, "limit"),
            Err(DocumentError::Oversized)
        ));
        std::fs::write(root.join("binary"), [0xff]).unwrap();
        assert!(matches!(
            read_repository_file(&root, "binary"),
            Err(DocumentError::Failed)
        ));
        assert!(matches!(read_repository_file(&root, ".."), Err(DocumentError::Failed)));
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Builds a vault-scoped search callback on the backend runtime.
pub(crate) fn vault_search(domains: DomainServices, vault: Option<String>) -> SearchVault {
    Rc::new(move |query, field| {
        let requests = domains.requests.clone();
        let vault = vault.clone();
        domains.runtime.spawn(async move {
            merged_vault_search(&requests, vault, query, field)
                .await
                .map_err(|_| ())
        })
    })
}

/// Resolve the exact phase's workspace. Never substitute the project folder for a missing agent workspace.
async fn phase_file_root(
    store: &Store,
    project: &dyn ProjectSudoService,
    ticket: &TicketId,
    stage: u32,
) -> Result<Option<PathBuf>, ()> {
    let detail = store.ticket_detail(ticket).await.map_err(|_| ())?;
    let ticket = &detail.view.ticket;
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage)
        .ok_or(())?;
    if entry.definition.user_workspace() {
        return Ok(store
            .project(&ticket.project_id.0)
            .await
            .map_err(|_| ())?
            .local_binding
            .and_then(|binding| binding.root));
    }
    let location = project
        .read_work_location(ReadWorkLocationInput {
            project_id: ticket.project_id.0.clone(),
            flow_id: entry.child_flow_id.ok_or(())?,
            execution_id: entry.execution_id.ok_or(())?,
        })
        .await
        .map_err(|_| ())?;
    Ok(location.workspace_path.map(PathBuf::from))
}

/// Supplies the file viewer's existing store and confined-file reads on the backend runtime.
pub(crate) fn file_loader(domains: DomainServices) -> FileLoad {
    Rc::new(move |source| {
        let store = domains.store.clone();
        let project_service = domains.project.clone();
        let ticket_service = domains.ticket.clone();
        domains.runtime.spawn(async move {
            let content = match source {
                FileSource::Linked { root, path, .. } => read_confined_file(&root, &path).await.map_err(|_| ()),
                FileSource::Phase {
                    ticket, stage, path, ..
                } => {
                    if let Some(root) = phase_file_root(&store, project_service.as_ref(), &ticket, stage).await? {
                        match tokio::fs::metadata(&root).await {
                            Ok(_) => {
                                return read_confined_file(&root, &path)
                                    .await
                                    .map_err(|_| ())
                                    .map(|content| FileSnapshot { content, binding: None });
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(_) => return Err(()),
                        }
                    }
                    let output = project_service
                        .read_landed_file(ReadLandedFileInput {
                            ticket_id: ticket,
                            stage_number: stage,
                            path: PathBuf::from(path),
                        })
                        .await
                        .map_err(|_| ())?;
                    return Ok(FileSnapshot {
                        content: output.content,
                        binding: Some(output.binding),
                    });
                }
                FileSource::Workbook {
                    project,
                    workbook,
                    path,
                } => {
                    let key = ["workbook-text:", &workbook.to_string()].concat();
                    let output = store
                        .query(Scope::Project, &project, &key, |requests| {
                            let project_id = Some(project.clone());
                            async move {
                                dispatch_resolve_workbooks(
                                    &requests,
                                    ResolveWorkbooksInput {
                                        project_id,
                                        workbook_ids: vec![workbook.to_string()],
                                    },
                                )
                                .await
                            }
                        })
                        .await
                        .map_err(|_| ())?;
                    output
                        .resolved
                        .docs
                        .iter()
                        .chain(output.resolved.exemplars.iter())
                        .find(|text| text.file.path == path)
                        .map(|text| text.text.clone())
                        .ok_or(())
                }
                FileSource::Document {
                    ticket,
                    document,
                    version,
                    ..
                } => {
                    let key = ["document-text:", &document.0.to_string(), ":", &version.to_string()].concat();
                    store
                        .query(Scope::Ticket, &ticket.0, &key, |requests| {
                            let ticket_id = ticket.clone();
                            async move {
                                dispatch_read_ticket_document_versions(
                                    &requests,
                                    ReadTicketDocumentVersionsInput {
                                        ticket_id,
                                        document_id: document,
                                        version,
                                        compare_with: None,
                                    },
                                )
                                .await
                            }
                        })
                        .await
                        .map(|output| output.version.content.clone())
                        .map_err(|_| ())
                }
                FileSource::Received {
                    project, change, entry, ..
                } => {
                    let key = change.to_string();
                    let output = store
                        .query(Scope::Project, &project, &key, |requests| {
                            let project_id = project.clone();
                            async move {
                                dispatch_read_received_change(
                                    &requests,
                                    ReadReceivedChangeInput {
                                        project_id,
                                        change_id: change,
                                    },
                                )
                                .await
                            }
                        })
                        .await
                        .map_err(|_| ())?;
                    let artifact = &output.artifact;
                    let bytes = match entry {
                        ReceivedEntry::Patch { stage, index } => artifact
                            .patches
                            .iter()
                            .find(|series| series.stage == stage)
                            .and_then(|series| series.patches.get(index)),
                        ReceivedEntry::TreeFile(path) => artifact
                            .accepted_tree
                            .as_ref()
                            .and_then(|tree| tree.files.iter().find(|file| file.path == path))
                            .map(|file| &file.bytes),
                        ReceivedEntry::Document(id) => artifact
                            .documents
                            .iter()
                            .find(|doc| doc.id == id)
                            .map(|doc| &doc.content),
                    }
                    .ok_or(())?;
                    String::from_utf8(bytes.clone()).map_err(|_| ())
                }
                FileSource::Archived { ticket, entry, .. } => {
                    let output = ticket_service
                        .read_archived_ticket(ReadArchivedTicketInput { ticket_id: ticket })
                        .await
                        .map_err(|_| ())?;
                    let ArchivedTicketRead::Artifact(archive) = output.archive else {
                        return Err(());
                    };
                    match entry {
                        ArchivedEntry::Document { id, version } => {
                            let bytes = archive
                                .documents
                                .iter()
                                .find(|doc| doc.id == id)
                                .and_then(|doc| doc.versions.iter().find(|item| item.version == version))
                                .map(|item| &item.content)
                                .ok_or(())?;
                            String::from_utf8(bytes.clone()).map_err(|_| ())
                        }
                        ArchivedEntry::BuildStdout { ref id } | ArchivedEntry::BuildStderr { ref id } => {
                            let stdout = matches!(entry, ArchivedEntry::BuildStdout { .. });
                            let logs = archive
                                .builds
                                .iter()
                                .find(|build| &build.id == id)
                                .and_then(|build| build.logs.as_ref())
                                .ok_or(())?;
                            let ArchivedLogAvailability::Present {
                                stdout: out,
                                stderr: err,
                            } = logs
                            else {
                                return Err(());
                            };
                            String::from_utf8(if stdout { out } else { err }.clone().ok_or(())?).map_err(|_| ())
                        }
                        ArchivedEntry::Chat { id } => {
                            let chat = archive.chats.iter().find(|chat| chat.id == id).ok_or(())?;
                            serde_json::to_string_pretty(&chat.messages).map_err(|_| ())
                        }
                    }
                }
            }?;
            Ok(FileSnapshot { content, binding: None })
        })
    })
}

/// Loads attribution only for the exact landed snapshot supplied by the viewer.
pub(crate) fn attribution_loader(domains: DomainServices) -> AttributionLoad {
    Rc::new(move |source, snapshot, binding| {
        let project = domains.project.clone();
        domains.runtime.spawn(async move {
            let FileSource::Phase {
                ticket, stage, path, ..
            } = source
            else {
                return Err(());
            };
            let output = project
                .read_landed_attribution(ReadLandedAttributionInput {
                    ticket_id: ticket,
                    stage_number: stage,
                    path: PathBuf::from(path),
                    snapshot,
                    binding: Some(binding.clone()),
                })
                .await
                .map_err(|_| ())?;
            if output.binding.as_ref() != Some(&binding) {
                return Err(());
            }
            Ok(output.lines)
        })
    })
}

/// One Discuss catalog query, held by the store until a catalog or provider change.
pub(crate) async fn stored_discuss_query(store: &Store, name: &'static str) -> Result<Value, ()> {
    let operation = discuss_context_operation(name).ok_or(())?;
    store
        .query_global(GlobalUnit::DiscussCatalog, name, |requests| async move {
            (operation.dispatch)(requests, json!({}))
                .await
                .map_err(|_| ())
        })
        .await
        .map(|value| value.as_ref().clone())
}

/// The project's linked phase sets, as the store holds them until a Workshop or project change.
pub(crate) async fn stored_linked_sets(store: &Store, project_id: &str) -> Result<Vec<LinkedStageSet>, ()> {
    store
        .query(Scope::Project, project_id, "linked-stages", |requests| {
            let project_id = project_id.to_owned();
            async move {
                dispatch_list_linked_stage_definitions(&requests, ListLinkedStageDefinitionsInput { project_id }).await
            }
        })
        .await
        .map(|output| output.sets.clone())
        .map_err(|_| ())
}

/// A Workshop room's stable name in store keys.
fn room_key(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => "stages",
        WorkshopRoom::Tasks => "tasks",
        WorkshopRoom::Build => "build",
        WorkshopRoom::Context => "context",
        WorkshopRoom::Terrain => "terrain",
    }
}

/// The project's Workshop links for one room, as the store holds them until a Workshop or project change.
pub(crate) async fn stored_room_links(store: &Store, project_id: &str, room: WorkshopRoom) -> Result<Vec<LinkRow>, ()> {
    let key = ["links:", room_key(room)].concat();
    store
        .query(Scope::Project, project_id, &key, |requests| {
            let project_id = project_id.to_owned();
            async move {
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: Some(project_id),
                        room: Some(room),
                    },
                )
                .await
            }
        })
        .await
        .map(|output| output.links.clone())
        .map_err(|_| ())
}

/// One project's own workbooks, held by the store until that project changes.
pub(crate) async fn stored_project_workbooks(store: &Store, project_id: &str) -> Result<Vec<Workbook>, ()> {
    store
        .query(Scope::Project, project_id, "own", |requests| {
            let project_id = Some(project_id.to_owned());
            async move {
                dispatch_list_workbooks(
                    &requests,
                    ListWorkbooksInput {
                        level: Some(WorkbookLevel::Project),
                        project_id,
                    },
                )
                .await
            }
        })
        .await
        .map(|output| output.workbooks.clone())
        .map_err(|_| ())
}

/// The global workbooks, held once by the store until a change to what every project shares.
pub(crate) async fn stored_global_workbooks(store: &Store) -> Result<Vec<Workbook>, ()> {
    store
        .query_global(GlobalUnit::Workbooks, "", |requests| async move {
            dispatch_list_workbooks(
                &requests,
                ListWorkbooksInput {
                    level: Some(WorkbookLevel::Global),
                    project_id: None,
                },
            )
            .await
        })
        .await
        .map(|output| output.workbooks.clone())
        .map_err(|_| ())
}

/// In-process domain authorities and executor for retained UI surfaces.
#[derive(Clone)]
pub(crate) struct DomainServices {
    pub(crate) machine_pairing: Option<(Arc<dyn aves::auth::AuthSudoService>, Arc<dyn aves::bus::BusSudoService>)>,
    pub(crate) peer_proof: watch::Receiver<Option<PeerProof>>,
    pub(crate) requests: BusRpcContext,
    pub(crate) project: Arc<dyn ProjectSudoService>,
    pub(crate) ticket: Arc<dyn TicketSudoService>,
    pub(crate) gate: Arc<dyn GateSudoService>,
    pub(crate) debate: Option<Arc<dyn DebateOperatorService>>,
    pub(crate) subscription: Option<Arc<dyn SubscriptionSudoService>>,
    pub(crate) reviews: Arc<dyn ReviewSudoService>,
    pub(crate) tasks: Arc<dyn TaskSudoService>,
    pub(crate) documents: Option<Arc<dyn hades::documents::DocumentsSudoService>>,
    pub(crate) user: Arc<dyn UserSudoService>,
    pub(crate) discuss: Option<Arc<dyn DiscussStreamingService>>,
    pub(crate) provider_config: Option<Arc<dyn DiscussProviderConfigSudoService>>,
    pub(crate) workshop: Option<Arc<dyn WorkshopSudoService>>,
    /// Root custody service; absent when custody is unavailable.
    pub(crate) enclave: Option<Arc<dyn EnclaveManagementService>>,
    pub(crate) runtime: Handle,
    pub(crate) poller: hermes::Poller,
    pub(crate) roots: ProfileRoots,
    pub(crate) terminal_settings: watch::Receiver<Option<TerminalSettings>>,
    pub(crate) readers: ReaderWatches,
    /// The names the user gave paired machines.
    pub(crate) machine_names: watch::Receiver<MachineNameSettings>,
    /// The shared store of projects, tickets, chat sessions and the user's own state; every surface reads them
    /// through it.
    pub(crate) store: Store,
    subscribe: Arc<dyn Fn() -> broadcast::Receiver<YachBroadcast> + Send + Sync>,
}

impl DomainServices {
    /// Subscribe before an authoritative read; handle lag by rereading affected state.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<YachBroadcast> {
        (self.subscribe)()
    }

    /// What to call a paired machine: the name the user gave it, otherwise its short key.
    pub(crate) fn machine_name(&self, key: &str) -> String {
        self.machine_names
            .borrow()
            .name(key)
            .map_or_else(|| crate::labels::machines::peer_label(key), str::to_owned)
    }

    #[cfg(test)]
    pub(crate) fn for_test(requests: BusRpcContext, runtime: Handle) -> Self {
        let (broadcasts, _) = broadcast::channel(16);
        Self {
            machine_pairing: None,
            peer_proof: watch::channel(None).1,
            project: hades::project::unavailable_test_service(),
            ticket: hades::ticket::unavailable_test_service(),
            gate: hades::gate::unavailable_test_service(),
            debate: None,
            subscription: None,
            reviews: Arc::new(test_reviews::Unavailable),
            tasks: Arc::new(test_tasks::Unavailable),
            documents: None,
            user: hades::user::unavailable_test_service(),
            discuss: None,
            provider_config: None,
            workshop: None,
            enclave: Some(hades::enclave::rootless_test_service(&runtime)),
            store: Store::start(requests.clone(), runtime.clone(), broadcasts.subscribe(), None),
            poller: hermes::Poller::new(runtime.clone()),
            requests,
            runtime,
            roots: ProfileRoots::new(Default::default(), Default::default()),
            terminal_settings: watch::channel(None).1,
            readers: ReaderWatches::for_test(),
            machine_names: watch::channel(MachineNameSettings::default()).1,
            subscribe: Arc::new(move || broadcasts.subscribe()),
        }
    }
}

/// Shared live inputs for shell initialization and each newly created window.
#[derive(Clone)]
pub struct UserInterfaceInputs {
    pub(crate) application: Arc<YachBackend>,
    pub(crate) domains: DomainServices,
    pub(crate) discuss: DiscussBridge,
    pub(crate) shell_state: watch::Receiver<ShellStateSettings>,
    pub(crate) shell_state_writer: UserInterfaceStateWriter,
    pub(crate) runtime: Handle,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) assistant_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) workshop_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_supply: CredentialSupplyState,
    pub(crate) voice: VoiceServices,
}

impl UserInterfaceInputs {
    pub fn new(
        application: Arc<YachBackend>,
        discuss: DiscussBridge,
        store: Store,
        peer_proof: watch::Receiver<Option<PeerProof>>,
        runtime_inputs: (
            Handle,
            watch::Receiver<bool>,
            ConfigWatches,
            Arc<CredentialOwner>,
            CredentialSupplyState,
            ProfileRoots,
        ),
        voice: VoiceServices,
    ) -> Self {
        let (runtime, notifications, config_watches, credential_owner, credential_supply, roots) = runtime_inputs;
        let ConfigWatches {
            appearance,
            assistant_reading,
            workshop_reading,
            terminal,
            readers,
            machine_names,
            _keybinding_overrides: keybinding_overrides,
            _shell_state: shell_state,
            notification_routes,
            ..
        } = config_watches;
        let shell_state_writer = UserInterfaceStateWriter::new(Arc::clone(&application), &runtime);
        let requests = application.harness_connection().bus_requests;
        let domains = DomainServices {
            machine_pairing: Some((application.auth_sudo_service(), application.bus_sudo_service())),
            peer_proof,
            store,
            requests,
            project: application.project_sudo_service(),
            ticket: application.ticket_sudo_service(),
            gate: application.gate_sudo_service(),
            debate: Some(application.debate_sudo_service()),
            subscription: application.subscription_sudo_service(),
            reviews: application.reviews_sudo_service(),
            tasks: application.tasks_sudo_service(),
            documents: Some(application.documents_sudo_service()),
            user: application.user_sudo_service(),
            discuss: Some(application.discuss_streaming_service()),
            provider_config: Some(application.discuss_provider_config_service()),
            workshop: Some(application.workshop_sudo_service()),
            enclave: Some(application.enclave_management_service()),
            runtime: runtime.clone(),
            poller: hermes::Poller::new(runtime.clone()),
            roots,
            terminal_settings: terminal,
            readers,
            machine_names,
            subscribe: {
                let application = Arc::clone(&application);
                Arc::new(move || application.subscribe_broadcasts())
            },
        };
        Self {
            application,
            domains,
            discuss,
            shell_state,
            shell_state_writer,
            runtime,
            notifications,
            notification_routes,
            appearance,
            assistant_reading,
            workshop_reading,
            keybinding_overrides,
            credential_owner,
            credential_supply,
            voice,
        }
    }
}

#[cfg(test)]
mod test_tasks {
    use std::{future::Future, pin::Pin};

    use hades::tasks::{
        ListTaskSchemaCaptureFieldsInput, ReadTicketFileDeclarationsInput, SetTaskSchemaCaptureFieldInput, TaskError,
        TaskSchemaCaptureFieldSetOutput, TaskSchemaCaptureFieldsListedOutput, TaskSudoService,
        TicketFileDeclarationsReadOutput,
    };

    pub(super) struct Unavailable;

    impl TaskSudoService for Unavailable {
        fn set_task_schema_capture_field<'a, 'b>(
            &'a self,
            _: SetTaskSchemaCaptureFieldInput,
        ) -> Pin<Box<dyn Future<Output = Result<TaskSchemaCaptureFieldSetOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(TaskError::ChannelSend) })
        }

        fn list_task_schema_capture_fields<'a, 'b>(
            &'a self,
            _: ListTaskSchemaCaptureFieldsInput,
        ) -> Pin<Box<dyn Future<Output = Result<TaskSchemaCaptureFieldsListedOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(TaskError::ChannelSend) })
        }

        fn read_ticket_file_declarations<'a, 'b>(
            &'a self,
            _: ReadTicketFileDeclarationsInput,
        ) -> Pin<Box<dyn Future<Output = Result<TicketFileDeclarationsReadOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(TaskError::ChannelSend) })
        }
    }
}

#[cfg(test)]
mod test_reviews {
    use hades::reviews::{
        CreateReviewAsUserInput, DecideFindingAsUserInput, FinalizeReviewAsUserInput, FindingDecidedOutput,
        ReviewCreatedOutput, ReviewError, ReviewFinalizedOutput, ReviewSudoService,
    };
    use std::{future::Future, pin::Pin};

    pub(super) struct Unavailable;

    impl ReviewSudoService for Unavailable {
        fn create_review_as_user<'a, 'b>(
            &'a self,
            _: CreateReviewAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<ReviewCreatedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }
        fn decide_finding_as_user<'a, 'b>(
            &'a self,
            _: DecideFindingAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<FindingDecidedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }

        fn finalize_review_as_user<'a, 'b>(
            &'a self,
            _: FinalizeReviewAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<ReviewFinalizedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }
    }
}

pub(crate) trait UserInterfaceSurfaces {
    fn domains(&self) -> Option<DomainServices> {
        None
    }
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks;
    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings>;
    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts>;
}

pub(crate) struct UserInterfaceRuntime {
    pub(crate) shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
    pub(crate) domains: Option<DomainServices>,
}

pub(crate) struct UserInterfaceEventTasks {
    pub(crate) discuss: Task<()>,
    pub(crate) bus: Task<()>,
}

pub(crate) struct LiveSettingsSurfaceFactory {
    pub(crate) application: Arc<YachBackend>,
    pub(crate) domains: DomainServices,
    pub(crate) discuss: DiscussBridge,
    pub(crate) runtime: Handle,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_supply: CredentialSupplyState,
}

impl UserInterfaceSurfaces for LiveSettingsSurfaceFactory {
    fn domains(&self) -> Option<DomainServices> {
        Some(self.domains.clone())
    }
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
        UserInterfaceEventTasks {
            discuss: watch_bridge_with(&self.discuss, cx, |shell, cx| shell.welcome_bridge_changed(cx)),
            bus: watch_bus(&self.application, cx, YachUserInterface::record_domain_event),
        }
    }

    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
        crate::settings::build_application_settings(
            cx,
            crate::settings::SettingsInputs {
                runtime: self.runtime.clone(),
                application: Arc::clone(&self.application),
                notifications: self.notifications.clone(),
                notification_routes: self.notification_routes.clone(),
                appearance: self.appearance.clone(),
                credential_owner: Arc::clone(&self.credential_owner),
                credential_service: self.application.messaging_runtime_service(),
                hooks_management: self.application.hooks_management_service(),
                hooks_secrets: self.application.hooks_secret_service(),
                credential_supply: self.credential_supply.clone(),
                close,
            },
        )
    }

    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts> {
        cx.new(|cx| {
            KeyboardShortcuts::new(
                self.runtime.clone(),
                self.application.harness_connection().bus_requests.clone(),
                close,
                window,
                cx,
            )
        })
    }
}
