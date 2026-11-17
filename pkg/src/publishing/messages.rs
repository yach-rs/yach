use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::PublishingDomain;
use super::types::{
    ConfigurationFacts, CredentialGrant, CredentialSummary, Materialized, OperationRecord, OperationStatus, Profile,
    ProviderInfo, PublishingError,
};
use crate::ticket::{ProjectId, TicketId};

/// A request to the publishing actor.
pub struct PublishingRequest {
    pub payload: PublishingRequestPayload,
    pub reply_to: oneshot::Sender<Result<PublishingResponse, PublishingError>>,
}

/// Public publishing operations and user-only credential grants.
#[aves::bus_requests(marker = PublishingDomain, context = BusRpcContext, root_error = PublishingError, domain_error = PublishingError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PublishingRequestPayload {
    #[operation(name = "listProviders", kind = "query", response = ProvidersListedOutput, response_variant = "ProvidersListed")]
    ListProviders,
    #[operation(name = "createProfile", kind = "mutation", response = ProfileCreatedOutput, response_variant = "ProfileCreated")]
    CreateProfile {
        name: String,
        provider: String,
        settings: Value,
    },
    #[operation(name = "updateProfile", kind = "mutation", response = ProfileUpdatedOutput, response_variant = "ProfileUpdated")]
    UpdateProfile { id: Uuid, name: String, settings: Value },
    #[operation(name = "deleteProfile", kind = "mutation", response = ProfileDeletedOutput, response_variant = "ProfileDeleted")]
    DeleteProfile { id: Uuid },
    #[operation(name = "listProfiles", kind = "query", response = ProfilesListedOutput, response_variant = "ProfilesListed")]
    ListProfiles { project_id: Option<ProjectId> },
    #[operation(name = "setProfileProjects", kind = "mutation", response = ProfileProjectsSetOutput, response_variant = "ProfileProjectsSet")]
    SetProfileProjects {
        profile_id: Uuid,
        project_ids: Vec<ProjectId>,
    },
    #[operation(name = "listProfileProjects", kind = "query", response = ProfileProjectsListedOutput, response_variant = "ProfileProjectsListed")]
    ListProfileProjects { profile_id: Uuid },
    #[operation(name = "materialize", kind = "mutation", response = MaterializedOutput, response_variant = "Materialized")]
    Materialize { profile_id: Uuid, project_id: ProjectId },
    #[operation(name = "listCredentialMetadata", kind = "query", response = CredentialMetadataListedOutput, response_variant = "CredentialMetadataListed")]
    ListCredentialMetadata,
    #[operation(name = "listOutcomes", kind = "query", response = OutcomesListedOutput, response_variant = "OutcomesListed")]
    ListOutcomes { ticket_id: TicketId },
    #[privileged(reason = "Credential grants are user-only authority")]
    #[serde(skip)]
    SetCredentialGrant { credential_id: Uuid, project_id: ProjectId },
    #[privileged(reason = "Credential grants are user-only authority")]
    #[serde(skip)]
    RemoveCredentialGrant { credential_id: Uuid, project_id: ProjectId },
    #[privileged(reason = "Credential grant inventory is user-only authority")]
    #[serde(skip)]
    ListCredentialGrants {
        credential_id: Option<Uuid>,
        project_id: Option<ProjectId>,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        ConfigurationFacts, CredentialGrant, CredentialSummary, Materialized, OperationRecord, OperationStatus,
        Profile, ProjectId, ProviderInfo, TicketId, Uuid,
    };
    use serde::{Deserialize, Serialize};
    /// Publishing operation responses.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum PublishingResponse {
        ProvidersListed {
            providers: Vec<ProviderInfo>,
        },
        ProfileCreated {
            profile: Profile,
        },
        ProfileUpdated {
            profile: Profile,
        },
        ProfileDeleted,
        ProfilesListed {
            profiles: Vec<Profile>,
            facts: Vec<ConfigurationFacts>,
        },
        ProfileProjectsSet,
        ProfileProjectsListed {
            project_ids: Vec<ProjectId>,
        },
        Materialized {
            materialized: Materialized,
        },
        CredentialMetadataListed {
            credentials: Vec<CredentialSummary>,
        },
        OutcomesListed {
            operations: Vec<OperationRecord>,
        },
        CredentialGrantSet,
        CredentialGrantRemoved,
        CredentialGrantsListed {
            grants: Vec<CredentialGrant>,
        },
        OutcomeRecorded {
            ticket_id: Option<TicketId>,
            operation_id: Uuid,
            status: OperationStatus,
        },
    }
}

pub use responses::{
    CredentialGrantRemovedOutput, CredentialGrantSetOutput, CredentialGrantsListedOutput,
    CredentialMetadataListedOutput, MaterializedOutput, OutcomesListedOutput, ProfileCreatedOutput,
    ProfileDeletedOutput, ProfileProjectsListedOutput, ProfileProjectsSetOutput, ProfileUpdatedOutput,
    ProfilesListedOutput, ProvidersListedOutput, PublishingResponse,
};

/// Publishing outcome notifications.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PublishingBroadcast {
    OutcomeRecorded {
        ticket_id: Option<TicketId>,
        operation_id: Uuid,
        status: OperationStatus,
    },
}
