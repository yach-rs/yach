//! Per-change chain registration.

use crate::project::{ProjectError, ProjectSudoService, RegisterPrivateArchiveInput};
use crate::ticket::TicketId;

/// Hands an already-prepared private change to the Project-owned registration seam.
pub(super) async fn register_private(
    project: &dyn ProjectSudoService,
    ticket_id: TicketId,
    content_digest: String,
    change_id: uuid::Uuid,
    format_version: u32,
) -> Result<(), ProjectError> {
    project
        .register_private_archive(RegisterPrivateArchiveInput {
            ticket_id,
            content_digest,
            change_id,
            format_version,
        })
        .await?;
    Ok(())
}
