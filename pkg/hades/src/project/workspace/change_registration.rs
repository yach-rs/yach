//! Durable registration recovery for private and collaborator changes.

use aves::auth::MachineIssuerId;
use aves::coordination::messages::{GetSubmissionStatusInput, SubmissionStatus, dispatch_get_submission_status};
use aves::coordination::{BlobHash, CoordinationEventId, DomainId, MachineId, RecordHash, SignedBody, UserId};
use aves::machine::ContentRoot;
use aves::machine::messages::{ImportContentInput, dispatch_import_content};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use turso::Connection;

use super::publish::publish_private_archive;
use super::{WorkspaceError, YachWorkspaceHook};
use crate::coordination::{
    ChangeRegistered, EnvelopeRef, GetMemberAuthorityInput, SignMachineRecordTypedInput, SignableMachineRecord,
    SubmitChangeRegisteredInput, dispatch_get_member_authority, dispatch_submit_change_registered,
};
use crate::enclave::{ReadCertificateAnchorInput, ReadMachineBindingInput};
use crate::utils::database::open_local_db;

const PENDING: &str = include_str!("queries/change_registration_pending.sql");
const SIGNING: &str = include_str!("queries/change_registration_signing.sql");
const SIGNED: &str = include_str!("queries/change_registration_signed.sql");
const SUBMITTED: &str = include_str!("queries/change_registration_submitted.sql");
const COMMITTED: &str = include_str!("queries/change_registration_committed.sql");
const INSERT: &str = include_str!("queries/change_registration_insert.sql");
const GET: &str = include_str!("queries/change_registration_get.sql");
const DESCRIPTOR: &str = include_str!("queries/change_registration_descriptor.sql");
const RESERVE: &str = include_str!("queries/change_registration_reserve.sql");
const FIND: &str = include_str!("queries/change_registration_find.sql");
const COMPLETE: &str = include_str!("queries/change_registration_complete.sql");
const STATUS: &str = include_str!("queries/change_registration_status.sql");

struct PendingChange {
    id: String,
    domain: String,
    descriptor: Option<String>,
    signed: Option<Vec<u8>>,
    event: Option<String>,
    state: String,
    ticket: String,
    kind: String,
    blob: Option<String>,
    version: i64,
    content_digest: String,
}

struct ReceivedSignedChange<'a> {
    id: &'a str,
    domain: DomainId,
    body: &'a ChangeRegistered,
    state: &'a str,
    bytes: &'a str,
    event: &'a str,
}

struct PrivateChangeInput<'a> {
    ticket_id: &'a str,
    change_id: uuid::Uuid,
    format_version: u32,
    domain: DomainId,
    owner: UserId,
    publisher: MachineId,
    issuer: MachineIssuerId,
    certificate_revision: u64,
}

trait PrivatePreparation: Sync {
    fn prepare(
        &self,
        hook: &YachWorkspaceHook,
        change: &PendingChange,
        domain: DomainId,
    ) -> impl std::future::Future<Output = Result<Option<ChangeRegistered>, WorkspaceError>> + Send;
}

struct LivePrivatePreparation;

impl PrivatePreparation for LivePrivatePreparation {
    async fn prepare(
        &self,
        hook: &YachWorkspaceHook,
        change: &PendingChange,
        domain: DomainId,
    ) -> Result<Option<ChangeRegistered>, WorkspaceError> {
        let Some((bus, _)) = hook.execution_chain().get() else {
            return Ok(None);
        };
        let (actual_domain, owner, publisher, issuer) = hook.private_identity().await?;
        if actual_domain != domain {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        let authority = dispatch_get_member_authority(bus, GetMemberAuthorityInput { domain, member: owner })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .authority;
        let revision = authority.map_or(0, |authority| authority.proof_revision);
        let id = uuid::Uuid::parse_str(&change.id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let version = u32::try_from(change.version).map_err(|_| WorkspaceError::JobRecordDescriptorInvalid)?;
        hook.prepare_private_change(PrivateChangeInput {
            ticket_id: &change.ticket,
            change_id: id,
            format_version: version,
            domain,
            owner,
            publisher,
            issuer,
            certificate_revision: revision,
        })
        .await
        .map(Some)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::project) enum ChangeAction {
    Submit,
    Wait,
    Commit,
    Reject,
}

/// Maps one observed chain status to the next recovery action.
pub(in crate::project) fn change_action(status: &SubmissionStatus) -> ChangeAction {
    match status {
        SubmissionStatus::Absent => ChangeAction::Submit,
        SubmissionStatus::Pending => ChangeAction::Wait,
        SubmissionStatus::Committed { .. } => ChangeAction::Commit,
        SubmissionStatus::Rejected { .. } => ChangeAction::Reject,
    }
}

fn db_error(error: turso::Error) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

fn json_error(error: serde_json::Error) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

impl YachWorkspaceHook {
    async fn notify_received_registration(&self, connection: &Connection, id: &str) -> Result<(), WorkspaceError> {
        let Some(broadcasts) = self.project_broadcasts() else {
            return Ok(());
        };
        let mut rows = connection
            .query(
                include_str!("../queries/received_review_registration_projects.sql"),
                (id,),
            )
            .await
            .map_err(db_error)?;
        while let Some(row) = rows.next().await.map_err(db_error)? {
            let project_id: String = row.get(0).map_err(db_error)?;
            let change: String = row.get(1).map_err(db_error)?;
            let change_id =
                uuid::Uuid::parse_str(&change).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let _ = broadcasts
                .send(crate::project::ProjectBroadcast::ReceivedReviewChanged { project_id, change_id })
                .await;
        }
        Ok(())
    }

    async fn refuse_received_signing(
        &self,
        connection: &Connection,
        id: &str,
        state: &str,
        reason: &str,
    ) -> Result<(), WorkspaceError> {
        if state == "none" {
            let changed = connection
                .execute(
                    include_str!("../queries/received_review_registration_signing.sql"),
                    (id,),
                )
                .await
                .map_err(db_error)?;
            if changed != 1 {
                return Ok(());
            }
            self.notify_received_registration(connection, id).await?;
        }
        let changed = connection
            .execute(
                include_str!("../queries/received_review_registration_outcome.sql"),
                (id, "signing-refused", reason, chrono::Utc::now().timestamp_millis()),
            )
            .await
            .map_err(db_error)?;
        if changed == 1 {
            self.notify_received_registration(connection, id).await?;
        }
        Ok(())
    }

    /// Read the durable descriptor and lifecycle state of a reserved change.
    pub(in crate::project) async fn reserved_change_status(
        &self,
        change_id: uuid::Uuid,
    ) -> Result<(Option<ChangeRegistered>, String), WorkspaceError> {
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let id = change_id.to_string();
        let mut rows = connection
            .query(STATUS, (id.as_str(),))
            .await
            .map_err(db_error)?;
        let row = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?;
        let descriptor = row
            .get::<Option<String>>(0)
            .map_err(db_error)?
            .map(|value| serde_json::from_str(&value).map_err(json_error))
            .transpose()?;
        Ok((descriptor, row.get(1).map_err(db_error)?))
    }
    /// Reserve an immutable change identity before encryption, reusing it on retry.
    pub(in crate::project) async fn reserve_change(
        &self,
        ticket: &str,
        kind: &str,
        content_digest: &str,
        domain: DomainId,
        format_version: u32,
    ) -> Result<uuid::Uuid, WorkspaceError> {
        if ticket.is_empty()
            || content_digest.is_empty()
            || !matches!(kind, "private" | "collaborator")
            || format_version == 0
        {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let id = uuid::Uuid::new_v4().to_string();
        let domain = serde_json::to_string(&domain).map_err(json_error)?;
        connection
            .execute(
                RESERVE,
                (
                    id.as_str(),
                    ticket,
                    kind,
                    content_digest,
                    domain.as_str(),
                    i64::from(format_version),
                ),
            )
            .await
            .map_err(db_error)?;
        let mut rows = connection
            .query(FIND, (ticket, kind, content_digest))
            .await
            .map_err(db_error)?;
        let row = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?;
        if row.get::<String>(1).map_err(db_error)? != domain
            || row.get::<i64>(2).map_err(db_error)? != i64::from(format_version)
        {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        uuid::Uuid::parse_str(&row.get::<String>(0).map_err(db_error)?)
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))
    }

    async fn private_identity(&self) -> Result<(DomainId, UserId, MachineId, MachineIssuerId), WorkspaceError> {
        let enclave = self
            .certificate_anchor()
            .get()
            .and_then(ServiceReader::get)
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let domain = enclave
            .read_certificate_anchor(ReadCertificateAnchorInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .domain;
        let machine = self.local_machine_id().await?;
        let binding = enclave
            .read_machine_binding(ReadMachineBindingInput { machine_id: machine })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .binding
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let issuer = binding
            .body
            .machine_key
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok((domain, binding.body.user, machine, issuer))
    }

    /// Reserves the private change before attempting availability-dependent work.
    pub(in crate::project) async fn register_private_change(
        &self,
        ticket: &str,
        digest: &str,
        id: uuid::Uuid,
        version: u32,
    ) -> Result<(), WorkspaceError> {
        let enclave = self
            .certificate_anchor()
            .get()
            .and_then(ServiceReader::get)
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let domain = enclave
            .read_certificate_anchor(ReadCertificateAnchorInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .domain;
        let reserved = self
            .reserve_change(ticket, "private", digest, domain, version)
            .await?;
        if reserved != id {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(())
    }
    /// Prepares the ciphertext and the owner's single durable envelope reference.
    async fn prepare_private_change(&self, input: PrivateChangeInput<'_>) -> Result<ChangeRegistered, WorkspaceError> {
        let PrivateChangeInput {
            ticket_id,
            change_id,
            format_version,
            domain,
            owner,
            publisher,
            issuer,
            certificate_revision,
        } = input;
        let (bus, _) = self
            .execution_chain()
            .get()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let published = publish_private_archive(
            self.config_dir(),
            bus,
            ticket_id,
            change_id,
            format_version,
            issuer.clone(),
        )
        .await?;
        if published.envelopes.len() != 1 || published.envelopes[0].recipient != issuer {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        let ContentRoot::Raw(hash) = published.root else {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        };
        let bytes = serde_json::to_vec(&published.envelopes[0]).map_err(json_error)?;
        let digest = blake3::hash(&bytes);
        let reference = digest.to_hex().to_string();
        let tag = ["yach-change-envelope-", change_id.to_string().as_str()].concat();
        let envelope_root = dispatch_import_content(bus, ImportContentInput { tag, bytes })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .root;
        if !matches!(envelope_root, ContentRoot::Raw(root) if root.as_bytes() == digest.as_bytes()) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(ChangeRegistered {
            domain,
            owner,
            publisher,
            change_id: *change_id.as_bytes(),
            blob: BlobHash(*hash.as_bytes()),
            format_version,
            envelopes: vec![EnvelopeRef {
                target_machine: publisher,
                certificate_revision,
                envelope_reference: reference,
                envelope_digest: RecordHash(*digest.as_bytes()),
            }],
        })
    }

    /// Stores an immutable association before any signing or submission is attempted.
    pub(in crate::project) async fn register_change(
        &self,
        ticket_id: &str,
        kind: &str,
        content_digest: &str,
        body: &ChangeRegistered,
    ) -> Result<(), WorkspaceError> {
        if !matches!(kind, "private" | "collaborator") || body.format_version == 0 {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        if kind == "private" && (body.envelopes.len() != 1 || body.envelopes[0].target_machine != body.publisher) {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        let id = uuid::Uuid::from_bytes(body.change_id).to_string();
        let domain = serde_json::to_string(&body.domain).map_err(json_error)?;
        let descriptor = serde_json::to_string(body).map_err(json_error)?;
        let blob = blake3::Hash::from_bytes(body.blob.0).to_hex().to_string();
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                INSERT,
                turso::params![
                    id.as_str(),
                    ticket_id,
                    kind,
                    content_digest,
                    domain.as_str(),
                    descriptor.as_str(),
                    blob.as_str(),
                    i64::from(body.format_version)
                ],
            )
            .await
            .map_err(db_error)?;
        connection
            .execute(
                COMPLETE,
                turso::params![
                    id.as_str(),
                    descriptor.as_str(),
                    blob.as_str(),
                    ticket_id,
                    kind,
                    content_digest,
                    domain.as_str(),
                    i64::from(body.format_version)
                ],
            )
            .await
            .map_err(db_error)?;
        let mut rows = connection
            .query(GET, (id.as_str(),))
            .await
            .map_err(db_error)?;
        let row = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?;
        if row.get::<String>(0).map_err(db_error)? != ticket_id
            || row.get::<String>(1).map_err(db_error)? != kind
            || row.get::<String>(2).map_err(db_error)? != content_digest
            || row.get::<String>(3).map_err(db_error)? != domain
            || row.get::<String>(4).map_err(db_error)? != descriptor
            || row.get::<String>(5).map_err(db_error)? != blob
            || row.get::<i64>(6).map_err(db_error)? != i64::from(body.format_version)
        {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(())
    }
    /// Advances each durable registration independently; one failed row does not hide later rows.
    pub(in crate::project) async fn reconcile_change_registrations(&self) -> Result<(), WorkspaceError> {
        self.reconcile_changes_with(&LivePrivatePreparation).await
    }

    async fn reconcile_changes_with<P: PrivatePreparation>(&self, preparation: &P) -> Result<(), WorkspaceError> {
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(PENDING, ()).await.map_err(db_error)?;
        let mut changes = Vec::new();
        while let Some(row) = rows.next().await.map_err(db_error)? {
            changes.push(PendingChange {
                id: row.get(0).map_err(db_error)?,
                domain: row.get(1).map_err(db_error)?,
                descriptor: row.get(2).map_err(db_error)?,
                signed: row.get(3).map_err(db_error)?,
                event: row.get(4).map_err(db_error)?,
                state: row.get(5).map_err(db_error)?,
                ticket: row.get(6).map_err(db_error)?,
                kind: row.get(7).map_err(db_error)?,
                blob: row.get(8).map_err(db_error)?,
                version: row.get(9).map_err(db_error)?,
                content_digest: row.get(10).map_err(db_error)?,
            });
        }
        drop(rows);
        for change in changes {
            if let Err(error) = self.advance_change(&connection, change, preparation).await {
                tracing::warn!(%error, "change registration deferred");
            }
        }
        Ok(())
    }

    /// Advance one received-review registration using its persisted signed record.
    pub(in crate::project) async fn advance_received_registration(
        &self,
        registration_id: uuid::Uuid,
    ) -> Result<(), WorkspaceError> {
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let id = registration_id.to_string();
        let mut rows = connection
            .query(
                include_str!("../queries/received_review_registration_get.sql"),
                (id.as_str(),),
            )
            .await
            .map_err(db_error)?;
        let row = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?;
        let mut state: String = row.get(1).map_err(db_error)?;
        let outcome: Option<String> = row.get(2).map_err(db_error)?;
        let mut signed: Option<String> = row.get(5).map_err(db_error)?;
        let mut event: Option<String> = row.get(6).map_err(db_error)?;
        let descriptor: String = row.get(7).map_err(db_error)?;
        let domain_text: String = row.get(8).map_err(db_error)?;
        let reviewed: String = row.get(12).map_err(db_error)?;
        let height: String = row.get(13).map_err(db_error)?;
        let digest: String = row.get(14).map_err(db_error)?;
        drop(rows);
        if state == "committed" || matches!(outcome.as_deref(), Some("rejected" | "signing-refused")) {
            return Ok(());
        }
        let domain: DomainId = serde_json::from_str(&domain_text).map_err(json_error)?;
        let body: ChangeRegistered = serde_json::from_str(&descriptor).map_err(json_error)?;
        if body.domain != domain || body.change_id != *registration_id.as_bytes() {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        let Some((bus, signer)) = self.execution_chain().get() else {
            return Err(WorkspaceError::LandingHandoffUnavailable);
        };
        let signing_service = if matches!(state.as_str(), "none" | "pending-signing") {
            Some(
                signer
                    .as_ref()
                    .and_then(ServiceReader::get)
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?,
            )
        } else {
            None
        };
        let mut projects = connection
            .query(
                include_str!("../queries/received_review_registration_projects.sql"),
                (id.as_str(),),
            )
            .await
            .map_err(db_error)?;
        let project: String = projects
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorMismatch)?
            .get(0)
            .map_err(db_error)?;
        drop(projects);
        let reviewed_id =
            uuid::Uuid::parse_str(&reviewed).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        if let Err(error) = crate::project::received_reviews::authorize_registration(
            self.config_dir(),
            bus,
            &project,
            reviewed_id,
            &height,
            &digest,
            &body,
        )
        .await
        {
            if matches!(error, crate::project::ProjectError::SharedRecordNotAuthorized) && signing_service.is_some() {
                return self
                    .refuse_received_signing(&connection, &id, &state, &error.to_string())
                    .await;
            }
            return Err(WorkspaceError::RootRecord(Box::new(error)));
        }
        if matches!(state.as_str(), "none" | "pending-signing") {
            let service = signing_service.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
            let result = match service
                .sign_machine_record(SignMachineRecordTypedInput {
                    domain,
                    record: SignableMachineRecord::ChangeRegistered(body.clone()),
                })
                .await
            {
                Ok(result) => result,
                Err(error)
                    if matches!(
                        error.as_coordination(),
                        Some(aves::coordination::CoordinationError::SignatureInvalid)
                    ) =>
                {
                    return self
                        .refuse_received_signing(&connection, &id, &state, &error.to_string())
                        .await;
                }
                Err(error) => return Err(WorkspaceError::RootRecord(Box::new(error))),
            };
            if state == "none" {
                if connection
                    .execute(
                        include_str!("../queries/received_review_registration_signing.sql"),
                        (id.as_str(),),
                    )
                    .await
                    .map_err(db_error)?
                    != 1
                {
                    return Ok(());
                }
                self.notify_received_registration(&connection, &id).await?;
            }
            let bytes =
                String::from_utf8(result.signed_bytes).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let event_id = serde_json::to_string(&result.event_id).map_err(json_error)?;
            if connection
                .execute(
                    include_str!("../queries/received_review_registration_signed.sql"),
                    (id.as_str(), bytes.as_str(), event_id.as_str()),
                )
                .await
                .map_err(db_error)?
                != 1
            {
                return Ok(());
            }
            self.notify_received_registration(&connection, &id).await?;
            signed = Some(bytes);
            event = Some(event_id);
            state = "pending-submission".into();
        }
        self.advance_received_signed(
            &connection,
            bus,
            ReceivedSignedChange {
                id: &id,
                domain,
                body: &body,
                state: &state,
                bytes: signed
                    .as_deref()
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
                event: event
                    .as_deref()
                    .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
            },
        )
        .await
    }

    /// Check admission before replaying the immutable signed record.
    async fn advance_received_signed(
        &self,
        connection: &Connection,
        bus: &aves::bus::BusRpcContext,
        change: ReceivedSignedChange<'_>,
    ) -> Result<(), WorkspaceError> {
        let ReceivedSignedChange {
            id,
            domain,
            body,
            state,
            bytes,
            event,
        } = change;
        let record: SignedBody<ChangeRegistered> = serde_json::from_str(bytes).map_err(json_error)?;
        if &record.body != body {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        let event_id: CoordinationEventId = serde_json::from_str(event).map_err(json_error)?;
        let status = dispatch_get_submission_status(bus, GetSubmissionStatusInput { domain, event_id })
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .status;
        match change_action(&status) {
            ChangeAction::Submit => {
                dispatch_submit_change_registered(bus, SubmitChangeRegisteredInput { domain, record })
                    .await
                    .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                if state == "pending-submission" {
                    let changed = connection
                        .execute(
                            include_str!("../queries/received_review_registration_submitted.sql"),
                            (id,),
                        )
                        .await
                        .map_err(db_error)?;
                    if changed == 1 {
                        self.notify_received_registration(connection, id).await?;
                    }
                }
                let changed = connection
                    .execute(
                        include_str!("../queries/received_review_registration_outcome.sql"),
                        (id, "pending", "admitted", chrono::Utc::now().timestamp_millis()),
                    )
                    .await
                    .map_err(db_error)?;
                if changed == 1 {
                    self.notify_received_registration(connection, id).await?;
                }
            }
            action @ (ChangeAction::Wait | ChangeAction::Commit) => {
                if state == "pending-submission" {
                    let changed = connection
                        .execute(
                            include_str!("../queries/received_review_registration_submitted.sql"),
                            (id,),
                        )
                        .await
                        .map_err(db_error)?;
                    if changed == 1 {
                        self.notify_received_registration(connection, id).await?;
                    }
                }
                if action == ChangeAction::Commit {
                    let changed = connection
                        .execute(
                            include_str!("../queries/received_review_registration_committed.sql"),
                            (id,),
                        )
                        .await
                        .map_err(db_error)?;
                    if changed == 1 {
                        self.notify_received_registration(connection, id).await?;
                    }
                } else {
                    let changed = connection
                        .execute(
                            include_str!("../queries/received_review_registration_outcome.sql"),
                            (id, "pending", "admitted", chrono::Utc::now().timestamp_millis()),
                        )
                        .await
                        .map_err(db_error)?;
                    if changed == 1 {
                        self.notify_received_registration(connection, id).await?;
                    }
                }
            }
            ChangeAction::Reject => {
                let SubmissionStatus::Rejected { reason, .. } = status else {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                };
                let reason = serde_json::to_string(&reason).map_err(json_error)?;
                let changed = connection
                    .execute(
                        include_str!("../queries/received_review_registration_outcome.sql"),
                        (id, "rejected", reason, chrono::Utc::now().timestamp_millis()),
                    )
                    .await
                    .map_err(db_error)?;
                if changed == 1 {
                    self.notify_received_registration(connection, id).await?;
                }
            }
        }
        Ok(())
    }

    /// Retry a refused registration, returning the identity being advanced.
    pub(crate) async fn retry_received_registration(
        &self,
        registration_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, crate::project::ProjectError> {
        use crate::project::ProjectError;
        use crate::project::received_reviews::{
            ReceivedReviewSubmissionEnv, authorize_registration, read_submitted,
            submit_received_review_with_registration,
        };

        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let id = registration_id.to_string();
        let mut rows = connection
            .query(
                include_str!("../queries/received_review_registration_get.sql"),
                (id.as_str(),),
            )
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::ReceivedReviewInvalid)?;
        let review: String = row.get(0)?;
        let outcome: Option<String> = row.get(2)?;
        let body: ChangeRegistered = serde_json::from_str(&row.get::<String>(7)?)?;
        let reviewed: String = row.get(12)?;
        let height: String = row.get(13)?;
        let digest: String = row.get(14)?;
        drop(rows);
        let review_id = uuid::Uuid::parse_str(&review).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
        let change_id = uuid::Uuid::parse_str(&reviewed).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
        let (bus, _) = self
            .execution_chain()
            .get()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let mut projects = connection
            .query(
                include_str!("../queries/received_review_registration_projects.sql"),
                (id.as_str(),),
            )
            .await?;
        let project: String = projects
            .next()
            .await?
            .ok_or(ProjectError::ReceivedReviewInvalid)?
            .get(0)?;
        drop(projects);
        authorize_registration(self.config_dir(), bus, &project, change_id, &height, &digest, &body).await?;
        match outcome.as_deref() {
            Some("signing-refused") => {
                let changed = connection
                    .execute(
                        include_str!("../queries/received_review_registration_retry_signing.sql"),
                        (id.as_str(),),
                    )
                    .await?;
                if changed != 1 {
                    return Err(ProjectError::ReceivedReviewRetryNotNeeded);
                }
                self.notify_received_registration(&connection, &id).await?;
                self.advance_received_registration(registration_id).await?;
                Ok(registration_id)
            }
            Some("rejected") => {
                let submitted = read_submitted(self.config_dir(), body.domain, change_id).await?;
                let (_, saved) = submitted
                    .into_iter()
                    .find(|(id, _)| *id == review_id)
                    .ok_or(ProjectError::ReceivedReviewInvalid)?;
                let broadcasts = self
                    .project_broadcasts()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                let next = uuid::Uuid::new_v4();
                submit_received_review_with_registration(
                    ReceivedReviewSubmissionEnv {
                        hook: self,
                        data_dir: self.config_dir(),
                        context: bus,
                        peer: None,
                        broadcasts,
                    },
                    &project,
                    review_id,
                    &saved,
                    Some(next),
                )
                .await?;
                Ok(next)
            }
            _ => Err(ProjectError::ReceivedReviewRetryNotNeeded),
        }
    }

    /// Reconcile each recoverable received-review registration independently.
    pub(in crate::project) async fn reconcile_received_registrations(&self) -> Result<(), WorkspaceError> {
        let database = open_local_db(self.config_dir()).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(include_str!("../queries/received_review_registration_pending.sql"), ())
            .await
            .map_err(db_error)?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await.map_err(db_error)? {
            let id: String = row.get(0).map_err(db_error)?;
            ids.push(uuid::Uuid::parse_str(&id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?);
        }
        drop(rows);
        for id in ids {
            if let Err(error) = self.advance_received_registration(id).await {
                tracing::warn!(%error, "received review registration deferred");
            }
        }
        Ok(())
    }

    async fn advance_change<P: PrivatePreparation>(
        &self,
        connection: &Connection,
        mut change: PendingChange,
        preparation: &P,
    ) -> Result<(), WorkspaceError> {
        let domain: DomainId = serde_json::from_str(&change.domain).map_err(json_error)?;
        if change.descriptor.is_none() {
            if change.kind != "private" {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            let Some(body) = preparation.prepare(self, &change, domain).await? else {
                return Ok(());
            };
            let blob = blake3::Hash::from_bytes(body.blob.0).to_hex().to_string();
            if change
                .blob
                .as_deref()
                .is_some_and(|existing| existing != blob.as_str())
            {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
            let descriptor = serde_json::to_string(&body).map_err(json_error)?;
            let updated = if change.blob.is_some() {
                connection
                    .execute(DESCRIPTOR, (change.id.as_str(), descriptor.as_str()))
                    .await
            } else {
                connection
                    .execute(
                        COMPLETE,
                        turso::params![
                            change.id.as_str(),
                            descriptor.as_str(),
                            blob.as_str(),
                            change.ticket.as_str(),
                            change.kind.as_str(),
                            change.content_digest.as_str(),
                            change.domain.as_str(),
                            change.version
                        ],
                    )
                    .await
            }
            .map_err(db_error)?;
            if updated != 1 {
                return Ok(());
            }
            change.descriptor = Some(descriptor);
        }
        let Some(descriptor) = &change.descriptor else {
            return Ok(());
        };
        let body: ChangeRegistered = serde_json::from_str(descriptor).map_err(json_error)?;
        if body.domain != domain
            || uuid::Uuid::parse_str(&change.id)
                .ok()
                .map(|id| *id.as_bytes())
                != Some(body.change_id)
        {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        if change.state == "none" {
            connection
                .execute(SIGNING, (change.id.as_str(),))
                .await
                .map_err(db_error)?;
            change.state = "pending-signing".into();
        }
        let Some((bus, signer)) = self.execution_chain().get() else {
            return Ok(());
        };
        if change.state == "pending-signing" {
            let Some(service) = signer.as_ref().and_then(ServiceReader::get) else {
                return Ok(());
            };
            let result = service
                .sign_machine_record(SignMachineRecordTypedInput {
                    domain,
                    record: SignableMachineRecord::ChangeRegistered(body.clone()),
                })
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let event = serde_json::to_string(&result.event_id).map_err(json_error)?;
            let saved = connection
                .execute(
                    SIGNED,
                    (change.id.as_str(), result.signed_bytes.clone(), event.as_str()),
                )
                .await
                .map_err(db_error)?;
            if saved != 1 {
                return Ok(());
            }
            change.signed = Some(result.signed_bytes);
            change.event = Some(event);
            change.state = "pending-submission".into();
        }
        let bytes = change
            .signed
            .as_deref()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let signed: SignedBody<ChangeRegistered> = serde_json::from_slice(bytes).map_err(json_error)?;
        if signed.body != body {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        let event: CoordinationEventId = serde_json::from_str(
            change
                .event
                .as_deref()
                .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
        )
        .map_err(json_error)?;
        let status = dispatch_get_submission_status(
            bus,
            GetSubmissionStatusInput {
                domain,
                event_id: event,
            },
        )
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .status;
        match change_action(&status) {
            ChangeAction::Submit => {
                dispatch_submit_change_registered(bus, SubmitChangeRegisteredInput { domain, record: signed })
                    .await
                    .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                if change.state == "pending-submission" {
                    connection
                        .execute(SUBMITTED, (change.id.as_str(),))
                        .await
                        .map_err(db_error)?;
                }
            }
            action @ (ChangeAction::Wait | ChangeAction::Commit) => {
                if change.state == "pending-submission" {
                    connection
                        .execute(SUBMITTED, (change.id.as_str(),))
                        .await
                        .map_err(db_error)?;
                }
                if action == ChangeAction::Commit {
                    connection
                        .execute(COMMITTED, (change.id.as_str(),))
                        .await
                        .map_err(db_error)?;
                }
            }
            ChangeAction::Reject => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use aves::coordination::{BlobHash, DomainId, MachineId, RecordHash, UserId};
    use aves::utils::database::connect_database;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use tempfile::TempDir;

    use super::{PendingChange, PrivatePreparation, ReceivedSignedChange, WorkspaceError, YachWorkspaceHook};
    use crate::coordination::{
        ChangeRegistered, CoordinationSigned, EnvelopeRef, SignMachineRecordTypedInput, SignableMachineRecord,
        YachCoordinationError, YachCoordinationSudoService,
    };
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    struct AvailablePrivatePreparation;

    struct TestSigner;

    #[tokio::test]
    async fn received_absent_replays_persisted_signed_record() {
        use crate::coordination::{YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationResponse};
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::coordination::messages::{
            CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
        };
        use aves::coordination::{CoordinationEventId, PublicKey, SignedBody};
        use aves::runtime::ServiceReader;
        use aves::utils::test_support::MockBus;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct CountingSigner(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl YachCoordinationSudoService for CountingSigner {
            async fn sign_machine_record(
                &self,
                _: SignMachineRecordTypedInput,
            ) -> Result<CoordinationSigned, YachCoordinationError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                panic!("a stored record must not be signed again")
            }
        }

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let domain = DomainId([1; 32]);
        let publisher = MachineId([3; 32]);
        let body = ChangeRegistered {
            domain,
            owner: UserId([2; 32]),
            publisher,
            change_id: *uuid::Uuid::parse_str(&id).unwrap().as_bytes(),
            blob: BlobHash([4; 32]),
            format_version: 1042,
            envelopes: vec![EnvelopeRef {
                target_machine: publisher,
                certificate_revision: 1,
                envelope_reference: "envelope".into(),
                envelope_digest: RecordHash([5; 32]),
            }],
        };
        let record = SignedBody {
            body: body.clone(),
            signer: PublicKey([7; 32]),
            sig: [8; 64],
        };
        let bytes = serde_json::to_string(&record).unwrap();
        let event_id = CoordinationEventId::from_bytes([9; 32]);
        let event = serde_json::to_string(&event_id).unwrap();
        connection.execute("INSERT INTO received_reviews (id, collective_domain_id, change_id, committed_height, artifact_digest, reviewer, submitted_at, verdict, summary, changed_count, accepted_count, remaining_count) VALUES (?1, 'domain', 'change', '1', 'digest', 'reviewer', 1, 'comment', '', 0, 0, 0)", (id.as_str(),)).await.unwrap();
        connection.execute("INSERT INTO received_review_registrations (registration_id, review_id, collective_domain_id, owner, publisher, certificate_revision, reviewed_change_id, committed_height, artifact_digest, registration_body, state, signed_record, pin) VALUES (?1, ?1, ?2, 'owner', 'publisher', 1, 'change', '1', 'digest', ?3, 'pending-commit', ?4, ?5)", turso::params![id.clone(), serde_json::to_string(&domain).unwrap(), serde_json::to_string(&body).unwrap(), bytes.clone(), event.clone()]).await.unwrap();
        let mut config = StackedConfig::with_defaults();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        config.add_layer(user);
        let hook = YachWorkspaceHook::new(
            temp.path().to_path_buf(),
            UserSettings::from_config_and_home_dir(config, None).unwrap(),
        );
        let (sender, mut bus) = MockBus::new(8);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("received-review-test".into()));
        let calls = Arc::new(AtomicUsize::new(0));
        hook.set_execution_chain(
            context.clone(),
            ServiceReader::from_published_test_service(Arc::new(CountingSigner(calls.clone()))),
            ServiceReader::from_published_test_service(crate::enclave::certificate_anchor_test_service(domain)),
        );
        let expected = bytes.clone();
        let server = tokio::spawn(async move {
            let request = bus
                .recv_request()
                .await
                .unwrap()
                .test_downcast::<CoordinationRequest>()
                .ok()
                .unwrap();
            assert!(matches!(
                request.payload,
                CoordinationRequestPayload::GetSubmissionStatus { .. }
            ));
            request
                .reply_to
                .send(Ok(CoordinationResponse::SubmissionStatus {
                    status: SubmissionStatus::Absent,
                }))
                .unwrap();
            let request = bus
                .recv_request()
                .await
                .unwrap()
                .test_downcast::<YachCoordinationRequest>()
                .ok()
                .unwrap();
            let YachCoordinationRequestPayload::SubmitChangeRegistered { record, .. } = request.payload else {
                panic!("expected replay")
            };
            assert_eq!(serde_json::to_string(&record).unwrap(), expected);
            request
                .reply_to
                .send(Ok(YachCoordinationResponse::TransactionSubmitted { event_id }))
                .unwrap();
        });
        let mut rows = connection
            .query(
                include_str!("../queries/received_review_registration_get.sql"),
                (id.as_str(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let stored: String = row.get(5).unwrap();
        let stored_event: String = row.get(6).unwrap();
        drop(rows);
        hook.advance_received_signed(
            &connection,
            &context,
            ReceivedSignedChange {
                id: &id,
                domain,
                body: &body,
                state: "pending-commit",
                bytes: &stored,
                event: &stored_event,
            },
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let mut rows = connection
            .query(
                include_str!("../queries/received_review_registration_get.sql"),
                (id.as_str(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(5).unwrap(), bytes);
    }

    #[async_trait::async_trait]
    impl YachCoordinationSudoService for TestSigner {
        async fn sign_machine_record(
            &self,
            input: SignMachineRecordTypedInput,
        ) -> Result<CoordinationSigned, YachCoordinationError> {
            use aves::coordination::{CoordinationEventId, PublicKey, SignedBody};
            let SignableMachineRecord::ChangeRegistered(body) = input.record else {
                panic!("unexpected record")
            };
            Ok(CoordinationSigned {
                signed_bytes: serde_json::to_vec(&SignedBody {
                    body,
                    signer: PublicKey([7; 32]),
                    sig: [8; 64],
                })
                .unwrap(),
                event_id: CoordinationEventId::from_bytes([9; 32]),
            })
        }
    }

    impl PrivatePreparation for AvailablePrivatePreparation {
        async fn prepare(
            &self,
            _: &YachWorkspaceHook,
            change: &PendingChange,
            domain: DomainId,
        ) -> Result<Option<ChangeRegistered>, WorkspaceError> {
            let publisher = MachineId([3; 32]);
            Ok(Some(ChangeRegistered {
                domain,
                owner: UserId([2; 32]),
                publisher,
                change_id: *uuid::Uuid::parse_str(&change.id).unwrap().as_bytes(),
                blob: BlobHash([4; 32]),
                format_version: change.version as u32,
                envelopes: vec![EnvelopeRef {
                    target_machine: publisher,
                    certificate_revision: 0,
                    envelope_reference: "envelope".into(),
                    envelope_digest: RecordHash([5; 32]),
                }],
            }))
        }
    }

    #[tokio::test]
    async fn repeated_reservation_reuses_change_id() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings);
        let domain = DomainId([1; 32]);
        let first = hook
            .reserve_change("ticket", "collaborator", "digest", domain, 1041)
            .await
            .unwrap();
        let second = hook
            .reserve_change("ticket", "collaborator", "digest", domain, 1041)
            .await
            .unwrap();
        assert_eq!(first, second);
        let record = ChangeRegistered {
            domain,
            owner: aves::coordination::UserId([2; 32]),
            publisher: aves::coordination::MachineId([3; 32]),
            change_id: *first.as_bytes(),
            blob: aves::coordination::BlobHash([4; 32]),
            format_version: 1041,
            envelopes: vec![],
        };
        hook.register_change("ticket", "collaborator", "digest", &record)
            .await
            .unwrap();
        hook.register_change("ticket", "collaborator", "digest", &record)
            .await
            .unwrap();
        let (stored, state) = hook.reserved_change_status(first).await.unwrap();
        assert_eq!(stored, Some(record));
        assert_eq!(state, "none");
        assert!(
            hook.reserve_change("ticket", "collaborator", "digest", DomainId([2; 32]), 1041)
                .await
                .is_err()
        );
        assert!(
            hook.reserve_change("ticket", "collaborator", "digest", domain, 1042)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn private_registration_reserves_before_machine_identity_is_available() {
        use aves::runtime::ServiceReader;
        use uuid::Uuid;

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('private-ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        connection
            .execute("INSERT INTO ticket_archives(ticket_id) VALUES ('private-ticket')", ())
            .await
            .unwrap();
        let id = Uuid::new_v4();
        connection.execute("INSERT INTO ticket_archive_index(ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('private-ticket', 'private-ticket.parquet', 'digest', ?1)", (id.to_string(),)).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let hook = YachWorkspaceHook::new(
            temp.path().to_path_buf(),
            UserSettings::from_config_and_home_dir(config, None).unwrap(),
        );
        let domain = DomainId([1; 32]);
        assert!(
            hook.certificate_anchor()
                .set(ServiceReader::from_published_test_service(
                    crate::enclave::certificate_anchor_test_service(domain),
                ))
                .is_ok()
        );
        hook.register_private_change("private-ticket", "digest", id, 1)
            .await
            .unwrap();
        hook.reconcile_change_registrations().await.unwrap();
        let (descriptor, state) = hook.reserved_change_status(id).await.unwrap();
        assert_eq!(state, "none");
        assert!(descriptor.is_none());
        assert_eq!(
            hook.reserve_change("private-ticket", "private", "digest", domain, 1)
                .await
                .unwrap(),
            id
        );
        // The same sweep advances the reserved row once preparation and chain services return.
        use crate::coordination::{YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationResponse};
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::coordination::messages::{
            CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
        };
        use aves::coordination::{CoordinationEventId, Height};
        use aves::utils::test_support::MockBus;
        let (sender, mut bus) = MockBus::new(8);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("change-test".into()));
        hook.set_execution_chain(
            context,
            ServiceReader::from_published_test_service(std::sync::Arc::new(TestSigner)),
            ServiceReader::from_published_test_service(crate::enclave::certificate_anchor_test_service(domain)),
        );
        let server = tokio::spawn(async move {
            for round in 0..2 {
                let envelope = bus.recv_request().await.unwrap();
                let request = envelope
                    .test_downcast::<CoordinationRequest>()
                    .ok()
                    .unwrap();
                assert!(matches!(
                    request.payload,
                    CoordinationRequestPayload::GetSubmissionStatus { .. }
                ));
                let status = if round == 0 {
                    SubmissionStatus::Absent
                } else {
                    SubmissionStatus::Committed { height: Height(1) }
                };
                request
                    .reply_to
                    .send(Ok(CoordinationResponse::SubmissionStatus { status }))
                    .unwrap();
                if round == 0 {
                    let envelope = bus.recv_request().await.unwrap();
                    let request = envelope
                        .test_downcast::<YachCoordinationRequest>()
                        .ok()
                        .unwrap();
                    assert!(matches!(
                        request.payload,
                        YachCoordinationRequestPayload::SubmitChangeRegistered { .. }
                    ));
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::TransactionSubmitted {
                            event_id: CoordinationEventId::from_bytes([9; 32]),
                        }))
                        .unwrap();
                }
            }
        });
        hook.reconcile_changes_with(&AvailablePrivatePreparation)
            .await
            .unwrap();
        let (descriptor, state) = hook.reserved_change_status(id).await.unwrap();
        assert_eq!(state, "pending-commit");
        let descriptor = descriptor.unwrap();
        assert_eq!(descriptor.change_id, *id.as_bytes());
        assert_eq!(descriptor.envelopes.len(), 1);
        let mut rows = connection
            .query(
                "SELECT blob_hash FROM ticket_archive_changes WHERE change_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let blob: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(blob, blake3::Hash::from_bytes([4; 32]).to_hex().to_string());
        drop(rows);
        hook.reconcile_changes_with(&AvailablePrivatePreparation)
            .await
            .unwrap();
        server.await.unwrap();
        let (_, state) = hook.reserved_change_status(id).await.unwrap();
        assert_eq!(state, "committed");
    }
}
