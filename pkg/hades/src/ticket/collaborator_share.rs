use std::collections::HashSet;
use std::path::Path;

use uuid::Uuid;

use crate::project::{ProjectSudoService, PublishCollaboratorChangeInput};

use super::types::{TicketError, TicketId};
use super::{archive, archive_artifact, shape};

/// Publish only the reduced export of a finalized private archive.
pub(super) async fn share(
    root: &Path,
    project: &dyn ProjectSudoService,
    ticket_id: &TicketId,
) -> Result<(Uuid, String), TicketError> {
    if archive::status(root, ticket_id).await? != Some(true) {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let ticket = shape::read_ticket(root, ticket_id, &HashSet::new()).await?;
    let artifact = archive_artifact::collaborator_export(root, &ticket).await?;
    let published = project
        .publish_collaborator_change(PublishCollaboratorChangeInput { artifact })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    Ok((published.change_id, published.state))
}
