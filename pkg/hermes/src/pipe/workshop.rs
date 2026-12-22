//! Workshop pipe handlers. Integration: `WorkshopCalls::new`, `WorkshopCalls::handle`,
//! and `BuildLinkBridge::new`, `BuildLinkBridge::link`, `BuildLinkBridge::unlink`.
//! The host service set owns the bridge; only the handler maps failures to HostError.

use std::sync::Arc;

use aves::bus::BusRpcContext;
use hades::app::ProfileRoots;
use hades::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, ListProjectsInput, ProjectMachineKind, SonyaScope,
    dispatch_ensure_sonya_scope_session, dispatch_list_projects, ensure_sonya_project, project_sonya_provider,
};
use hades::ticket::ProjectId;
use hades::user::{UserState, WorkshopRoom};
use hades::workshop::{
    DeleteBuildInput, LinkRow, LinkWorkInput, ListWorkshopLinksInput, ListWorkshopWorkInput,
    OpenResearcherSessionInput, RoomPayload, SaveBuildInput, UnlinkWorkInput, WorkItemRow, WorkshopError,
    WorkshopSudoService, dispatch_delete_build, dispatch_list_workshop_links, dispatch_list_workshop_work,
    dispatch_open_researcher_session, dispatch_save_build,
};
use uuid::Uuid;

use super::payloads::{BuildLinkSummary, ScopeSelection};
use super::types::{Call, CallSuccess};
use crate::Store;

/// A privileged bridge which never accepts arbitrary Workshop link identifiers.
#[derive(Clone)]
pub struct BuildLinkBridge {
    sudo: Arc<dyn WorkshopSudoService>,
    requests: BusRpcContext,
}

impl BuildLinkBridge {
    /// Bind the host's existing Workshop service and local bus context.
    pub fn new(sudo: Arc<dyn WorkshopSudoService>, requests: BusRpcContext) -> Self {
        Self { sudo, requests }
    }

    async fn item(&self, id: Uuid) -> Result<WorkItemRow, WorkshopError> {
        dispatch_list_workshop_work(
            &self.requests,
            ListWorkshopWorkInput {
                room: Some(WorkshopRoom::Build),
            },
        )
        .await?
        .items
        .into_iter()
        .find(|item| {
            item.id == id.to_string()
                && item.room == WorkshopRoom::Build
                && item.revisions.iter().any(|revision| {
                    revision.revision == item.current_revision && matches!(&revision.payload, RoomPayload::Build(_))
                })
        })
        .ok_or(WorkshopError::NotFound)
    }

    async fn links(&self, project_id: Option<String>) -> Result<Vec<LinkRow>, WorkshopError> {
        Ok(dispatch_list_workshop_links(
            &self.requests,
            ListWorkshopLinksInput {
                project_id,
                room: Some(WorkshopRoom::Build),
            },
        )
        .await?
        .links)
    }

    /// Link only a current Build-room revision to an offered project repository.
    async fn link(&self, work_item_id: Uuid, project_id: String, revision: i64) -> Result<LinkRow, WorkshopError> {
        let item = self.item(work_item_id).await?;
        if item.current_revision != revision {
            return Err(WorkshopError::StaleRevision);
        }
        let projects = dispatch_list_projects(&self.requests, ListProjectsInput {}).await?;
        if !projects.projects.iter().any(|project| {
            project.id == project_id && !project.archived && project.machine_kind == ProjectMachineKind::UserRepository
        }) {
            return Err(WorkshopError::NotFound);
        }
        if self
            .links(Some(project_id.clone()))
            .await?
            .iter()
            .any(|link| !link.detached && link.work_item_id == item.id)
        {
            return Err(WorkshopError::AlreadyLinked);
        }
        Ok(self
            .sudo
            .link_work(LinkWorkInput {
                work_item_id,
                project_id,
                revision,
            })
            .await?
            .link)
    }

    /// Resolve the active Build-room link on the host before unlinking it.
    async fn unlink(&self, work_item_id: Uuid, project_id: String) -> Result<LinkRow, WorkshopError> {
        let item = self.item(work_item_id).await?;
        let link = self
            .links(Some(project_id))
            .await?
            .into_iter()
            .find(|link| !link.detached && link.work_item_id == item.id)
            .ok_or(WorkshopError::NotFound)?;
        let link_id = Uuid::parse_str(&link.id).map_err(|_| WorkshopError::InvalidInput)?;
        Ok(self
            .sudo
            .unlink_work(UnlinkWorkInput { link_id })
            .await?
            .link)
    }
}

fn summary(link: LinkRow) -> BuildLinkSummary {
    BuildLinkSummary {
        id: link.work_item_id,
        project_id: link.project_id,
        revision: link.current_revision,
        pending_revision: link.pending_revision,
        pending_reason: link.pending_reason_code,
    }
}

type Cause = Box<dyn std::error::Error + Send + Sync>;

/// Host dependencies for the closed set of Workshop calls.
pub(crate) struct WorkshopCalls<'a> {
    requests: &'a BusRpcContext,
    roots: &'a ProfileRoots,
    store: &'a Store,
    links: &'a BuildLinkBridge,
}

impl<'a> WorkshopCalls<'a> {
    pub(crate) fn new(
        requests: &'a BusRpcContext,
        roots: &'a ProfileRoots,
        store: &'a Store,
        links: &'a BuildLinkBridge,
    ) -> Self {
        Self {
            requests,
            roots,
            store,
            links,
        }
    }

    fn user(&self) -> Result<Arc<UserState>, WorkshopError> {
        self.store
            .user_state()
            .and_then(Result::ok)
            .ok_or(WorkshopError::EvidenceUnavailable)
    }

    fn unlocked(&self) -> Result<(), WorkshopError> {
        let user = self.user()?;
        if !user.workshop_visible() || !user.tabs_unlocked() {
            return Err(WorkshopError::EvidenceUnavailable);
        }
        Ok(())
    }

    async fn scope(&self, selection: ScopeSelection) -> Result<CallSuccess, Cause> {
        let user = self.user()?;
        let fallback = user.first_touch.selected_provider.clone();
        let (scope, provider) = match selection {
            ScopeSelection::Application => {
                if !user.workshop_visible() {
                    return Err(WorkshopError::EvidenceUnavailable.into());
                }
                let project = ensure_sonya_project(self.roots).await?;
                let provider = project_sonya_provider(self.roots.data_dir(), &project.id)
                    .await?
                    .or(fallback);
                (SonyaScope::Application, provider)
            }
            ScopeSelection::Project { project_id } => (
                SonyaScope::Project {
                    project_id: ProjectId(project_id),
                },
                fallback,
            ),
        };
        let provider = provider
            .filter(|provider| !provider.trim().is_empty())
            .ok_or(WorkshopError::ResearcherUnavailable)?;
        let result = dispatch_ensure_sonya_scope_session(
            self.requests,
            EnsureSonyaScopeSessionInput {
                scope,
                mode: EnsureMode::Launch,
                provider,
                tooling: Default::default(),
            },
        )
        .await?;
        Ok(CallSuccess::ScopeSession {
            session: result.session_id,
        })
    }

    /// Execute a Workshop call; failures are logged locally and contain no client text.
    pub(crate) async fn handle(&self, call: Call) -> Result<CallSuccess, ()> {
        self.call(call).await.map_err(|error| {
            tracing::warn!(%error, "Peer pipe Workshop call failed");
        })
    }

    async fn call(&self, call: Call) -> Result<CallSuccess, Cause> {
        if let Call::EnsureScopeSession { scope } = call {
            return self.scope(scope).await;
        }
        self.unlocked()?;
        Ok(match call {
            Call::OpenResearcherSession { room } => {
                let result =
                    dispatch_open_researcher_session(self.requests, OpenResearcherSessionInput { room }).await?;
                CallSuccess::ResearcherSession {
                    session: result.session.session_id.parse()?,
                }
            }
            Call::ListBuildLinks {} => CallSuccess::BuildLinks {
                links: self
                    .links
                    .links(None)
                    .await?
                    .into_iter()
                    .filter(|link| !link.detached)
                    .map(summary)
                    .collect(),
            },
            Call::SaveBuild { work_item_id, payload } => {
                if let Some(id) = work_item_id {
                    self.links.item(id).await?;
                }
                let result = dispatch_save_build(self.requests, SaveBuildInput { work_item_id, payload }).await?;
                CallSuccess::BuildSaved {
                    work_item_id: result.work_item_id,
                }
            }
            Call::DeleteBuild { work_item_id } => {
                self.links.item(work_item_id).await?;
                dispatch_delete_build(self.requests, DeleteBuildInput { work_item_id }).await?;
                CallSuccess::BuildDeleted
            }
            Call::LinkBuild {
                work_item_id,
                project_id,
                revision,
            } => CallSuccess::BuildLinked {
                link: summary(self.links.link(work_item_id, project_id, revision).await?),
            },
            Call::UnlinkBuild {
                work_item_id,
                project_id,
            } => CallSuccess::BuildLinked {
                link: summary(self.links.unlink(work_item_id, project_id).await?),
            },
            _ => return Err(WorkshopError::InvalidInput.into()),
        })
    }
}
