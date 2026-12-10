//! Controller-side calls to a remote Project domain.

use aves::auth::{AuthSudoService, MachineIssuerId, PairingOwner};
use aves::bus::RemoteOperationError;
use aves::machine::{MachinePeerService, MachinePeerServices, call_remote_operation_with};
use aves::runtime::ServiceReader;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::project::messages::{
    AcknowledgeDelegationResultInput, DelegateFlowInput, DelegatedStageLandedOutput, DelegationUpdatedOutput,
    InterruptDelegationInput, LandDelegationInput, PROJECT_REQUEST_PAYLOAD_OPERATIONS, PairingBundleReadOutput,
    ReadDelegationInput, ReadPairingBundleInput,
};

/// Peer services are retained so every call obtains the current transport endpoint.
#[derive(Clone)]
pub(crate) struct DelegationPeer {
    machine: MachinePeerServices,
    pairing_owner: PairingOwner,
    auth_service: ServiceReader<dyn AuthSudoService>,
}

/// Failures at the remote delegation boundary, retaining their original sources.
#[derive(Debug, thiserror::Error)]
pub enum DelegationClientError {
    /// The operation, authentication service, or connectivity is unavailable.
    #[error("Delegation transport or authentication is unavailable")]
    RemoteUnavailable,
    /// The request or response could not be serialized or decoded.
    #[error("The delegation operation could not be encoded or decoded")]
    Wire(#[source] serde_json::Error),
    /// A remote operation failed outside the rejection and domain categories.
    #[error("The remote delegation operation failed")]
    Remote(#[source] RemoteOperationError),
    /// The remote operation was rejected.
    #[error("The remote delegation operation was rejected")]
    Rejected(#[source] RemoteOperationError),
    /// The remote Project domain returned an error.
    #[error("The remote project rejected the delegation operation")]
    Domain(#[source] RemoteOperationError),
}

impl From<RemoteOperationError> for DelegationClientError {
    fn from(error: RemoteOperationError) -> Self {
        match error {
            RemoteOperationError::ConnectivityDisabled => Self::RemoteUnavailable,
            RemoteOperationError::Rejected(_) => Self::Rejected(error),
            RemoteOperationError::Domain(_) => Self::Domain(error),
            _ => Self::Remote(error),
        }
    }
}

impl DelegationPeer {
    /// Constructs a client only when both native peer inputs were supplied.
    pub(crate) fn new(
        pairing_owner: Option<PairingOwner>,
        machine: Option<MachinePeerServices>,
        auth_service: ServiceReader<dyn AuthSudoService>,
    ) -> Option<Self> {
        Some(Self {
            pairing_owner: pairing_owner?,
            machine: machine?,
            auth_service,
        })
    }

    /// Calls a registered Project operation using the pairing owner; unavailable, wire and remote failures are returned.
    pub(crate) async fn call<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let qualified = PROJECT_REQUEST_PAYLOAD_OPERATIONS
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Ticket operation over the same authenticated peer transport.
    pub(crate) async fn call_ticket<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors =
            crate::ticket::ticket_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Task catalog operation over the authenticated peer transport.
    pub(crate) async fn call_task<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors = crate::tasks::task_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Review operation over the authenticated peer transport.
    pub(crate) async fn call_review<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors =
            crate::reviews::review_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered User operation over the authenticated peer transport.
    pub(crate) async fn call_user<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors = crate::user::user_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Workshop operation over the authenticated peer transport.
    pub(crate) async fn call_workshop<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors =
            crate::workshop::workshop_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Documents operation over the authenticated peer transport.
    pub(crate) async fn call_documents<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors =
            crate::documents::documents_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    /// Calls a registered Discuss operation over the authenticated peer transport.
    pub(crate) async fn call_discuss<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        operation: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let descriptors = corv::discuss_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
        let qualified = descriptors
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        self.call_qualified(target, qualified, input).await
    }

    async fn call_qualified<I: Serialize, O: DeserializeOwned>(
        &self,
        target: MachineIssuerId,
        qualified: &str,
        input: I,
    ) -> Result<O, DelegationClientError> {
        let input = serde_json::to_value(input).map_err(DelegationClientError::Wire)?;
        let auth_service = self
            .auth_service
            .get()
            .ok_or(DelegationClientError::RemoteUnavailable)?;
        if !self.machine.connectivity.is_enabled() {
            return Err(DelegationClientError::RemoteUnavailable);
        }
        let (endpoint, _) = self.machine.transport().await;
        let output: Value = call_remote_operation_with(
            &endpoint,
            &self.pairing_owner,
            &auth_service,
            target,
            qualified.to_owned(),
            input,
        )
        .await?;
        serde_json::from_value(output).map_err(DelegationClientError::Wire)
    }

    /// Requests a remote flow launch using paired authority; returns any call or remote rejection error.
    pub(crate) async fn delegate_flow(
        &self,
        target: MachineIssuerId,
        input: DelegateFlowInput,
    ) -> Result<DelegationUpdatedOutput, DelegationClientError> {
        self.call(target, "delegateFlow", input).await
    }

    /// Reads a remote pairing bundle using paired authority; returns any call or remote rejection error.
    pub(crate) async fn read_pairing_bundle(
        &self,
        target: MachineIssuerId,
        input: ReadPairingBundleInput,
    ) -> Result<PairingBundleReadOutput, DelegationClientError> {
        self.call(target, "readPairingBundle", input).await
    }

    /// Reads a remote delegation using paired authority; returns any call or remote rejection error.
    pub(crate) async fn read_delegation(
        &self,
        target: MachineIssuerId,
        input: ReadDelegationInput,
    ) -> Result<DelegationUpdatedOutput, DelegationClientError> {
        self.call(target, "readDelegation", input).await
    }

    /// Acknowledges a remote result using paired authority; returns any call or remote rejection error.
    pub(crate) async fn acknowledge_result(
        &self,
        target: MachineIssuerId,
        input: AcknowledgeDelegationResultInput,
    ) -> Result<DelegationUpdatedOutput, DelegationClientError> {
        self.call(target, "acknowledgeDelegationResult", input)
            .await
    }

    /// Requests interruption of a remote delegation using paired authority; returns any call or remote rejection error.
    pub(crate) async fn interrupt_delegation(
        &self,
        target: MachineIssuerId,
        input: InterruptDelegationInput,
    ) -> Result<DelegationUpdatedOutput, DelegationClientError> {
        self.call(target, "interruptDelegation", input).await
    }

    /// Sends a landing decision using paired authority; returns any call or remote rejection error.
    pub(crate) async fn land_delegation(
        &self,
        target: MachineIssuerId,
        input: LandDelegationInput,
    ) -> Result<DelegatedStageLandedOutput, DelegationClientError> {
        self.call(target, "landDelegation", input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::messages::{DelegatedDisposition, LandingOutcome};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn control_inputs_use_generated_wire_shape() {
        let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let id = Uuid::nil();
        let expected = json!({"controller": controller, "delegationId": id});
        assert_eq!(
            serde_json::to_value(ReadDelegationInput {
                controller: controller.clone(),
                delegation_id: id
            })
            .unwrap(),
            expected
        );
        assert_eq!(
            serde_json::to_value(InterruptDelegationInput {
                controller: controller.clone(),
                delegation_id: id
            })
            .unwrap(),
            expected
        );
        assert_eq!(
            serde_json::to_value(LandDelegationInput {
                controller: controller.clone(),
                delegation_id: id,
                decision: LandingOutcome::Accepted,
                disposition: DelegatedDisposition::Accepted {
                    blob_uri: ["iroh-blob://", &"00".repeat(32)].concat(),
                    blob_hash: aves::coordination::BlobHash([0; 32]),
                    schema_version: 1,
                },
            })
            .unwrap(),
            json!({"controller": controller, "delegationId": id, "decision": "accepted", "disposition": {"accepted": {"blobUri": ((["iroh-blob://", &"00".repeat(32)].concat())), "blobHash": (serde_json::to_value(aves::coordination::BlobHash([0; 32])).unwrap()), "schemaVersion": 1}}})
        );
    }

    #[test]
    fn record_inputs_use_requester_bound_generated_operations() {
        use crate::project::messages::{ListDelegatedExecutionRecordsInput, OpenDelegatedExecutionRecordInput};
        use aves::flow::{FlowExecutionId, FlowId};
        let requester = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
        let flow_id = FlowId(Uuid::nil());
        let execution_id = FlowExecutionId(Uuid::nil());
        let list = ListDelegatedExecutionRecordsInput {
            project_id: "project".into(),
            requester: requester.clone(),
            offset: 16,
        };
        let open = OpenDelegatedExecutionRecordInput {
            project_id: "project".into(),
            flow_id,
            execution_id,
            requester: requester.clone(),
        };
        assert_eq!(
            serde_json::to_value(list).unwrap(),
            json!({"projectId":"project", "requester":requester, "offset":16})
        );
        assert_eq!(
            serde_json::to_value(open).unwrap(),
            json!({"projectId":"project", "flowId":flow_id, "executionId":execution_id, "requester":requester})
        );
        for operation in ["listDelegatedExecutionRecords", "openDelegatedExecutionRecord"] {
            assert!(
                PROJECT_REQUEST_PAYLOAD_OPERATIONS
                    .iter()
                    .any(|entry| entry.operation == operation)
            );
        }
    }

    #[test]
    fn remote_errors_preserve_category_and_source() {
        assert!(matches!(
            DelegationClientError::from(RemoteOperationError::ConnectivityDisabled),
            DelegationClientError::RemoteUnavailable
        ));
        assert!(matches!(
            DelegationClientError::from(RemoteOperationError::Domain(json!({"failure": true}))),
            DelegationClientError::Domain(RemoteOperationError::Domain(_))
        ));
        assert!(matches!(
            DelegationClientError::from(RemoteOperationError::TooLarge { limit: 1, actual: 2 }),
            DelegationClientError::Remote(RemoteOperationError::TooLarge { .. })
        ));
    }
}
