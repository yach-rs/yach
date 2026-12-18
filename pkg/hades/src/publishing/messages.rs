use aves::bus::BusRpcContext;
use aves::coordination::MachineId;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::PublishingDomain;
use super::types::{OperationRecord, OperationStatus, PublishingError};
use crate::coordination::ScopedPublicationKey;
use crate::ticket::TicketId;

/// A request to the publishing actor.
pub struct PublishingRequest {
    pub payload: PublishingRequestPayload,
    pub reply_to: oneshot::Sender<Result<PublishingResponse, PublishingError>>,
}

/// Result of looking up one recipient's retained envelope.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum SharedEnvelopeLookup {
    Missing,
    Pending,
    Prepared {
        envelope_reference: Vec<u8>,
        envelope_digest: Vec<u8>,
        envelope_bytes: Vec<u8>,
    },
}

/// Public publication outcomes and the local custody read of retained recipient envelopes.
#[aves::bus_requests(marker = PublishingDomain, context = BusRpcContext, root_error = PublishingError, domain_error = PublishingError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PublishingRequestPayload {
    #[operation(name = "listOutcomes", kind = "query", response = OutcomesListedOutput, response_variant = "OutcomesListed")]
    ListOutcomes { ticket_id: TicketId },
    #[privileged(reason = "Retained recipient envelopes are local publishing custody")]
    #[serde(skip)]
    ReadSharedEnvelope {
        key: ScopedPublicationKey,
        record_root: String,
        target_machine: MachineId,
        certificate_revision: i64,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{OperationRecord, OperationStatus, SharedEnvelopeLookup, TicketId, Uuid};
    use serde::{Deserialize, Serialize};
    /// Publishing operation responses.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum PublishingResponse {
        OutcomesListed {
            operations: Vec<OperationRecord>,
        },
        SharedEnvelopeRead {
            lookup: SharedEnvelopeLookup,
        },
        OutcomeRecorded {
            ticket_id: Option<TicketId>,
            operation_id: Uuid,
            status: OperationStatus,
        },
    }
}

pub use responses::{OutcomesListedOutput, PublishingResponse, SharedEnvelopeReadOutput};

/// Publishing outcome notifications.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PublishingBroadcast {
    OutcomeRecorded {
        ticket_id: Option<TicketId>,
        operation_id: Uuid,
        status: OperationStatus,
    },
}
