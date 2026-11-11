use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;
use jj_lib::settings::UserSettings;
use std::sync::Arc;

use crate::application_ui::labels::project as labels;
use crate::ticket::TicketSudoService;
use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    CheckRecordDependencyInput, CommitBackStageInput, CurrentScriptsReadOutput, LandingColumnsReadOutput,
    ProjectBroadcast, ProjectPrivilegedCheckRecordDependency, ProjectPrivilegedCommitBackStage,
    ProjectPrivilegedReadCurrentScripts, ProjectPrivilegedReadLandingColumns, ProjectPrivilegedReadStageLanding,
    ProjectPrivilegedReadWorkLocation, ProjectPrivilegedResolveTicketCommit, ProjectPrivilegedSaveWorkspaceIntent,
    ProjectPrivilegedSetWorkspaceCancelMode, ProjectPrivilegedValidateProjectRoot, ProjectRequest,
    ProjectRequestPayload, ProjectRootValidatedOutput, ProjectSudoServicePrivilegeMapping, ReadCurrentScriptsInput,
    ReadLandingColumnsInput, ReadStageLandingInput, ReadWorkLocationInput, RecordDependencyCheckedOutput,
    ResolveTicketCommitInput, SaveWorkspaceIntentInput, SetWorkspaceCancelModeInput, StageCommittedBackOutput,
    StageLandingReadOutput, TicketCommitResolvedOutput, ValidateProjectRootInput, WorkLocationReadOutput,
    WorkspaceCancelModeSetOutput, WorkspaceIntentSavedOutput,
};
use super::types::ProjectError;

/// Marker for Yach's project and handed-over repository domain.
pub struct ProjectDomain;

aves::domain! {
    marker ProjectDomain;

    request ProjectRequestPayload => ProjectResponse
    error = ProjectError
    transport = ProjectError
    transport_error_path = SharedInfraError
    target = "project";

    pub service ProjectSudoService {
        ValidateProjectRoot => ProjectRootValidated,
        SaveWorkspaceIntent => WorkspaceIntentSaved,
        SetWorkspaceCancelMode => WorkspaceCancelModeSet,
        CommitBackStage => StageCommittedBack,
        ReadStageLanding => StageLandingRead,
        ReadWorkLocation => WorkLocationRead,
        ResolveTicketCommit => TicketCommitResolved,
        ReadLandingColumns => LandingColumnsRead,
        ReadCurrentScripts => CurrentScriptsRead,
        CheckRecordDependency => RecordDependencyChecked,
    }

    outbound ProjectBroadcast => ProjectBroadcast {
        ProjectCreated { project_id } => ProjectCreated { project_id },
        ProjectRenamed { project_id, name } => ProjectRenamed { project_id, name },
        ProjectChanged { project_id } => ProjectChanged { project_id },
        GlobalCanvasChanged => GlobalCanvasChanged,
    }
}

impl From<SharedInfraError> for ProjectError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Project_generated_routing::ProjectGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for ProjectDomain
where
    YachBroadcast: Clone + Send + 'static,
    ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade>
        where
            YachBroadcast: Clone + Send + 'static,
            ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
        {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect(labels::PROJECT_CONFIG_DIRECTORY_REQUIRED)
                .0
                .clone();
            let settings = facade
                .input::<UserSettings>()
                .expect(labels::PROJECT_WORKSPACE_SETTINGS_REQUIRED)
                .clone();
            let service: ServicePublisher<dyn ProjectSudoService> = facade.publisher();
            let tickets = facade.reader::<dyn TicketSudoService>();
            if let Some(hook) = facade.input::<Arc<super::workspace::YachWorkspaceHook>>() {
                hook.set_ticket_reader(tickets.clone());
            }
            let context = facade.root_context().clone();
            let future = handle::new(facade.bus_mut(), config_dir, settings, service, tickets, context);
            Box::pin(async move {
                let handler = future.await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |_| Box::pin(async {}),
            stop: |_| Box::pin(async {}),
        }
    }
}
