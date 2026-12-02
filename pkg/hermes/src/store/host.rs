//! Where the store reads from: this machine's bus, or the bus of a paired host.

use std::future::Future;
use std::sync::Arc;

use aves::auth::{AuthSudoService, MachineIssuerId, PairingOwner};
use aves::bus::{BusRpcContext, RequestOperationDescriptor};
use aves::machine::{MachinePeerService, MachinePeerServices, call_remote_operation_with};
use hades::project::project_operation_descriptors_with_root_error;
use hades::ticket::ticket_operation_descriptors_with_root_error;
use hades::user::user_operation_descriptors_with_root_error;
use hades::utils::error::YachError;
use serde::{Serialize, de::DeserializeOwned};

use crate::errors::BusError;

/// One domain's published operations.
pub type Operations = Vec<RequestOperationDescriptor<BusRpcContext, YachError>>;

/// A paired host whose published bus operations this machine may call.
#[derive(Clone)]
pub struct RemoteHost {
    machine: MachinePeerServices,
    pairing_owner: PairingOwner,
    auth: Arc<dyn AuthSudoService>,
    host: MachineIssuerId,
}

impl RemoteHost {
    pub fn new(
        machine: MachinePeerServices,
        pairing_owner: PairingOwner,
        auth: Arc<dyn AuthSudoService>,
        host: MachineIssuerId,
    ) -> Self {
        Self {
            machine,
            pairing_owner,
            auth,
            host,
        }
    }

    /// The host this handle calls.
    pub fn id(&self) -> &MachineIssuerId {
        &self.host
    }

    /// Calls one published operation on the host and decodes its typed reply.
    pub async fn call<I: Serialize, O: DeserializeOwned>(
        &self,
        operations: Operations,
        operation: &str,
        input: I,
    ) -> Result<O, BusError> {
        let qualified = operations
            .iter()
            .find(|descriptor| descriptor.operation == operation)
            .map(|descriptor| descriptor.qualified_operation)
            .ok_or(BusError::InvalidRequest)?;
        let input = serde_json::to_value(input).map_err(BusError::Wire)?;
        if !self.machine.connectivity.is_enabled() {
            return Err(BusError::TransportUnavailable);
        }
        let (endpoint, _) = self.machine.transport().await;
        let output = call_remote_operation_with(
            &endpoint,
            &self.pairing_owner,
            &self.auth,
            self.host.clone(),
            qualified.to_owned(),
            input,
        )
        .await?;
        serde_json::from_value(output).map_err(BusError::Wire)
    }
}

/// The store's reads: typed dispatch on this machine's bus, or the same operation on the
/// paired host when the store follows one.
#[derive(Clone)]
pub(super) struct Reads {
    pub(super) requests: BusRpcContext,
    pub(super) remote: Option<RemoteHost>,
}

impl Reads {
    /// `local` is the typed dispatch used on this machine; `operation` names the same
    /// operation for the host. A failed host read is `Err(None)`.
    pub(super) async fn read<I, O, E, Fut>(
        &self,
        operations: fn() -> Operations,
        operation: &str,
        input: I,
        local: impl FnOnce(BusRpcContext, I) -> Fut,
    ) -> Result<O, Option<E>>
    where
        I: Serialize,
        O: DeserializeOwned,
        Fut: Future<Output = Result<O, E>>,
    {
        match &self.remote {
            Some(host) => host
                .call(operations(), operation, input)
                .await
                .map_err(|error| {
                    tracing::debug!(%error, operation, "Host read failed");
                    None
                }),
            None => local(self.requests.clone(), input).await.map_err(Some),
        }
    }

    /// One Project-domain read.
    pub(super) async fn project<I, O, E, Fut>(
        &self,
        operation: &str,
        input: I,
        local: impl FnOnce(BusRpcContext, I) -> Fut,
    ) -> Result<O, Option<E>>
    where
        I: Serialize,
        O: DeserializeOwned,
        Fut: Future<Output = Result<O, E>>,
    {
        self.read(project_operation_descriptors_with_root_error, operation, input, local)
            .await
    }

    /// One Ticket-domain read.
    pub(super) async fn ticket<I, O, E, Fut>(
        &self,
        operation: &str,
        input: I,
        local: impl FnOnce(BusRpcContext, I) -> Fut,
    ) -> Result<O, Option<E>>
    where
        I: Serialize,
        O: DeserializeOwned,
        Fut: Future<Output = Result<O, E>>,
    {
        self.read(ticket_operation_descriptors_with_root_error, operation, input, local)
            .await
    }

    /// One User-domain read. A store that follows a host shows that host's user.
    pub(super) async fn user<I, O, E, Fut>(
        &self,
        operation: &str,
        input: I,
        local: impl FnOnce(BusRpcContext, I) -> Fut,
    ) -> Result<O, Option<E>>
    where
        I: Serialize,
        O: DeserializeOwned,
        Fut: Future<Output = Result<O, E>>,
    {
        self.read(user_operation_descriptors_with_root_error, operation, input, local)
            .await
    }
}
