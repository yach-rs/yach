//! Private test-only factories for Ticket consumers outside this domain.

use std::sync::Arc;

use super::TicketSudoService;
use super::domain::TicketSudoServiceImpl;
pub(crate) use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};

/// A sudo service whose bus receiver is already dropped, for tests that never send requests.
pub(crate) fn unavailable_test_service() -> Arc<dyn TicketSudoService> {
    let (service, receiver) = TicketSudoServiceImpl::channel(1);
    drop(receiver);
    service
}

/// A live generated service channel for isolated consumer tests.
pub(crate) fn test_service_channel() -> (Arc<dyn TicketSudoService>, tokio::sync::mpsc::Receiver<TicketRequest>) {
    let (service, receiver) = TicketSudoServiceImpl::channel(8);
    (service, receiver)
}
