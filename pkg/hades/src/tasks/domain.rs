use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    ListTaskSchemaCaptureFieldsInput, ReadTicketFileDeclarationsInput, SetTaskSchemaCaptureFieldInput, TaskBroadcast,
    TaskPrivilegedListTaskSchemaCaptureFields, TaskPrivilegedReadTicketFileDeclarations,
    TaskPrivilegedSetTaskSchemaCaptureField, TaskRequest, TaskRequestPayload, TaskSchemaCaptureFieldSetOutput,
    TaskSchemaCaptureFieldsListedOutput, TaskSudoServicePrivilegeMapping, TicketFileDeclarationsReadOutput,
};
use super::types::TaskError;

/// Marker for the task domain.
pub struct TaskDomain;

aves::domain! {
    marker TaskDomain;
    request TaskRequestPayload => TaskResponse
    error = TaskError
    transport = TaskError
    transport_error_path = SharedInfraError
    target = "ticket_tasks";
    // Capture designations and their derived declarations stay off the agent surface.
    pub service TaskSudoService {
        SetTaskSchemaCaptureField => TaskSchemaCaptureFieldSet,
        ListTaskSchemaCaptureFields => TaskSchemaCaptureFieldsListed,
        ReadTicketFileDeclarations => TicketFileDeclarationsRead,
    }
    outbound TaskBroadcast => TaskBroadcast {
        TasksChanged { ticket_id } => TasksChanged { ticket_id },
        SchemasChanged => SchemasChanged,
    }
}

impl From<SharedInfraError> for TaskError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Task_generated_routing::TaskGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for TaskDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published")
                .data_dir
                .clone();
            let context = facade.root_context().clone();
            let service: ServicePublisher<dyn TaskSudoService> = facade.publisher();
            let identity = facade.reader::<dyn corv::DiscussIdentityService>();
            let project = facade.reader::<dyn crate::project::ProjectSudoService>();
            let future = handle::new(facade.bus_mut(), config_dir, context, service, identity, project);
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
