use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::application_ui::labels::gate as labels;
use crate::enclave::EnclaveManagementService;
use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    AddSonyaDenialInput, ApproveInput, DeclineInput, EvaluateGateInput, EvaluateSonyaAuthorityInput, GateBroadcast,
    GateDecisionRecordedOutput, GateDecisionsListedOutput, GateEvaluatedOutput, GatePrivilegedAddSonyaDenial,
    GatePrivilegedApprove, GatePrivilegedDecline, GatePrivilegedEvaluateGate, GatePrivilegedEvaluateSonyaAuthority,
    GatePrivilegedListDecisions, GatePrivilegedListUnlockCandidates, GatePrivilegedOverrideGate,
    GatePrivilegedReadSonyaAuthority, GatePrivilegedRemoveSonyaDenial, GatePrivilegedSetSonyaGeneralGrant, GateRequest,
    GateRequestPayload, GateSudoServicePrivilegeMapping, ListDecisionsInput, ListUnlockCandidatesInput,
    OverrideGateInput, ReadSonyaAuthorityInput, RemoveSonyaDenialInput, SetSonyaGeneralGrantInput,
    SonyaAuthorityEvaluatedOutput, SonyaAuthorityReadOutput, SonyaAuthorityUpdatedOutput, UnlockCandidatesListedOutput,
};
use super::types::GateError;

/// Marker for Yach's policy-only gate domain.
pub struct GateDomain;

aves::domain! {
    marker GateDomain;

    request GateRequestPayload => GateResponse
    error = GateError
    transport = GateError
    transport_error_path = SharedInfraError
    target = "gate";

    pub service GateSudoService {
        EvaluateGate => GateEvaluated,
        ListDecisions => GateDecisionsListed,
        ListUnlockCandidates => UnlockCandidatesListed,
        Approve => GateDecisionRecorded,
        Decline => GateDecisionRecorded,
        OverrideGate => GateDecisionRecorded,
        ReadSonyaAuthority => SonyaAuthorityRead,
        SetSonyaGeneralGrant => SonyaAuthorityUpdated,
        AddSonyaDenial => SonyaAuthorityUpdated,
        RemoveSonyaDenial => SonyaAuthorityUpdated,
        EvaluateSonyaAuthority => SonyaAuthorityEvaluated,
    }

    outbound GateBroadcast => GateBroadcast {
        DecisionRecorded { ticket_id, stage_number, decision } => DecisionRecorded { ticket_id, stage_number, decision },
    }
}

impl From<SharedInfraError> for GateError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Gate_generated_routing::GateGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for GateDomain
where
    YachBroadcast: Clone + Send + 'static,
    GateBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade>
        where
            YachBroadcast: Clone + Send + 'static,
            GateBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
        {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect(labels::GATE_CONFIG_DIRECTORY_REQUIRED)
                .0
                .clone();
            let service: ServicePublisher<dyn GateSudoService> = facade.publisher();
            let enclave = facade.reader::<dyn EnclaveManagementService>();
            let future = handle::new(facade.bus_mut(), config_dir, service, enclave);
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
