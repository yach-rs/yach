//! Durable receiver-side cache for committed shared publication records.

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::messages::{
    GetMemberAuthorityInput, ListPublicationsInput, ListShareGrantsInput, dispatch_get_member_authority,
    dispatch_list_publications, dispatch_list_share_grants,
};
use aves::coordination::{
    DomainId, MachineId, PublishedRecordRef, RecordAttestation, RegisteredTransaction, ScopedPublicationKey,
    ShareScope, SignedBody, UserId,
};
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::messages::{
    FetchContentFromPeerInput, PinContentInput, ReadContentInput, ReadMachineStatusInput, UnpinContentInput,
    dispatch_fetch_content_from_peer, dispatch_pin_content, dispatch_read_content, dispatch_read_machine_status,
    dispatch_unpin_content,
};
use aves::machine::{ContentEnvelope, ContentHash, ContentPeer, ContentRoot};
use aves::utils::database::connect_database;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::project::delegation::client::DelegationPeer;
use crate::project::messages::{
    ListSharedStoriesInput, OpenSharedStoryInput, ProjectBroadcast, ReadSharedRecipientEnvelopeInput,
    SharedRecipientEnvelopeReadOutput, SharedStoriesListedOutput, SharedStoryOpenedOutput,
};
use crate::project::records::SharedStoryDescriptor;
use crate::project::types::ProjectError;
use crate::project::workspace::{JobRecordStore, PublishedRecord, RecordColumns, RecordReadContext, WorkspaceError};
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::database::open_local_db;

const READ_SQL: &str = include_str!("queries/read_received_story.sql");
const INSERT_PENDING_SQL: &str = include_str!("queries/insert_received_story_pending.sql");
const INSERT_LISTED_SQL: &str = include_str!("queries/insert_received_story_listed.sql");
const LIST_BINDINGS_SQL: &str = include_str!("queries/list_enabled_collective_bindings.sql");
const LIST_NOTICES_SQL: &str = include_str!("queries/list_received_story_notices.sql");
const DISMISS_NOTICE_SQL: &str = include_str!("queries/dismiss_received_story_notice.sql");
const MARK_READY_SQL: &str = include_str!("queries/mark_received_story_ready.sql");
const MARK_PENDING_SQL: &str = include_str!("queries/mark_received_story_pending.sql");
const READ_BINDING_SQL: &str = include_str!("queries/read_collective_binding.sql");
const LIST_BINDING_ROWS_SQL: &str = include_str!("queries/list_received_stories_for_binding.sql");
const DELETE_SQL: &str = include_str!("queries/delete_received_story.sql");
const LIST_ROWS_SQL: &str = include_str!("queries/list_received_story_rows.sql");
const VALIDATE_BINDING_SQL: &str = include_str!("queries/validate_received_binding.sql");

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredDescriptor {
    key: ScopedPublicationKey,
    publisher: MachineId,
    record: PublishedRecordRef,
    height: u64,
}

/// A received story row plus the last chain height observed for its publication.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceivedStory {
    pub(crate) key: ScopedPublicationKey,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) flow_id: FlowId,
    pub(crate) last_committed_height: u64,
    pub(crate) cache_state: ReceivedCacheState,
    pub(crate) unseen: bool,
    pub(crate) attestation: ReceivedAttestation,
}

/// An unseen publication and the local project containing it.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceivedStoryNotice {
    pub(crate) project_id: String,
    pub(crate) story: ReceivedStory,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReceivedCacheState {
    Pending,
    Ready,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReceivedAttestation {
    Unattested,
    Reported { signature_valid: bool },
}

/// Decoded columns and the non-freshness-claiming committed height for one record.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceivedStoryRecord {
    pub(crate) columns: RecordColumns,
    pub(crate) last_committed_height: u64,
}

struct Row {
    descriptor: StoredDescriptor,
    envelopes: Vec<ContentEnvelope>,
    pin_name: String,
    ready: bool,
}

/// Select admitted peers certified by the current authority of each story origin.
async fn origin_machines(
    context: &BusRpcContext,
    domain: DomainId,
    origins: &[UserId],
    admitted: &[String],
) -> Vec<MachineIssuerId> {
    let mut targets = Vec::new();
    for origin in origins {
        let Ok(output) = dispatch_get_member_authority(
            context,
            GetMemberAuthorityInput {
                domain,
                member: *origin,
            },
        )
        .await
        else {
            continue;
        };
        let Some(authority) = output.authority else { continue };
        for certificate in authority.certified_machines {
            let machine = hex(&certificate.machine_key.0);
            if admitted
                .iter()
                .any(|peer| peer.eq_ignore_ascii_case(&machine))
                && let Ok(target) = machine.parse::<MachineIssuerId>()
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
    }
    targets
}

pub(super) async fn list_notices(config: &Path) -> Result<Vec<ReceivedStoryNotice>, ProjectError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_NOTICES_SQL, ()).await?;
    let mut notices = Vec::new();
    while let Some(row) = rows.next().await? {
        let descriptor: StoredDescriptor = serde_json::from_slice(&row.get::<Vec<u8>>(1)?)?;
        let height = u64::try_from(row.get::<i64>(2)?).map_err(|_| ProjectError::TaskDataInvalid)?;
        let mut story = received_story(descriptor.key, descriptor.record, height);
        story.unseen = true;
        notices.push(ReceivedStoryNotice {
            project_id: row.get(0)?,
            story,
        });
    }
    Ok(notices)
}

pub(super) async fn dismiss_notice(
    config: &Path,
    key: ScopedPublicationKey,
    execution: FlowExecutionId,
) -> Result<(), ProjectError> {
    validate_binding(config, key).await?;
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(key)?;
    let execution = execution.to_string();
    connection
        .execute(
            DISMISS_NOTICE_SQL,
            (
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution.as_str(),
            ),
        )
        .await?;
    Ok(())
}

/// Notify views after a local notice changes.
pub(super) async fn notify_story_change(config: &Path, domain: DomainId, broadcasts: &mpsc::Sender<ProjectBroadcast>) {
    let result: Result<(), ProjectError> = async {
        let database = open_local_db(config).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_BINDINGS_SQL, ()).await?;
        while let Some(row) = rows.next().await? {
            let bound: DomainId = serde_json::from_str(&row.get::<String>(1)?)?;
            if bound == domain {
                let _ = broadcasts
                    .send(ProjectBroadcast::ProjectChanged {
                        project_id: row.get(0)?,
                    })
                    .await;
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, "shared story refresh deferred");
    }
}

/// Records committed publications addressed to this user without fetching their payloads.
pub(super) async fn discover_received(
    config_dir: &Path,
    context: &BusRpcContext,
    selected_domain: Option<DomainId>,
    broadcasts: &mpsc::Sender<ProjectBroadcast>,
) -> Result<(), ProjectError> {
    let Some(user) = dispatch_get_user_state(context, GetUserStateInput {})
        .await
        .map_err(|_| ProjectError::SharingPending)?
        .state
        .public_id
    else {
        return Ok(());
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_BINDINGS_SQL, ()).await?;
    let mut bindings = Vec::new();
    while let Some(row) = rows.next().await? {
        let project: String = row.get(0)?;
        let domain: DomainId = match serde_json::from_str(&row.get::<String>(1)?) {
            Ok(domain) => domain,
            Err(error) => {
                tracing::warn!(%error, %project, "shared story binding invalid");
                continue;
            }
        };
        if selected_domain.is_none_or(|selected| selected == domain) {
            bindings.push((project, domain));
        }
    }
    drop(rows);
    for (project, domain) in bindings {
        let mut changed = false;
        let result: Result<(), ProjectError> = async {
            let grants = dispatch_list_share_grants(
                context,
                ListShareGrantsInput {
                    domain,
                    scope: None,
                    recipient: Some(user),
                },
            )
            .await
            .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
            .records;
            let publications = dispatch_list_publications(context, ListPublicationsInput { domain })
                .await
                .map_err(|error| ProjectError::SharingCoordination(Box::new(error)))?
                .records;
            for publication in publications {
                let key = publication.publication.key;
                if key.domain != domain
                    || !grants.iter().any(|grant| {
                        grant.active
                            && grant.recipient == user
                            && grant.grantor == key.origin_owner_user
                            && match grant.scope {
                                ShareScope::Ticket(ticket) => ticket == key.source_ticket_id,
                                ShareScope::Project(project) => project == key.source_project_id,
                            }
                    })
                {
                    continue;
                }
                for record in publication.publication.records {
                    let descriptor = StoredDescriptor {
                        key,
                        publisher: publication.publication.publisher,
                        record,
                        height: publication.height.0,
                    };
                    let values = key_params(key)?;
                    let execution = descriptor.record.source_execution_id.0.to_string();
                    let flow = descriptor.record.source_flow_id.0.to_string();
                    let bytes = serde_json::to_vec(&descriptor)?;
                    let height = i64::try_from(descriptor.height).map_err(|_| ProjectError::TaskDataInvalid)?;
                    let pin = pin_name(
                        domain,
                        key.origin_owner_user,
                        key,
                        descriptor.record.source_execution_id.0,
                    );
                    let inserted = connection
                        .execute(
                            INSERT_LISTED_SQL,
                            (
                                values.0.as_str(),
                                values.1.as_str(),
                                values.2.as_str(),
                                values.3.as_str(),
                                values.4.as_str(),
                                execution.as_str(),
                                flow.as_str(),
                                bytes.as_slice(),
                                &b"[]"[..],
                                height,
                                pin.as_str(),
                            ),
                        )
                        .await?
                        > 0;
                    changed |= inserted;
                }
            }
            Ok(())
        }
        .await;
        if changed {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project.clone(),
                })
                .await;
        }
        if let Err(error) = result {
            tracing::warn!(%error, %project, "shared story discovery deferred");
        }
    }
    Ok(())
}

/// Lists cached records and overlays current producer listings when the peer is reachable.
pub(crate) async fn list_received(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    project_id: &str,
) -> Result<Vec<ReceivedStory>, ProjectError> {
    let binding = read_binding(config_dir, project_id).await?;
    let mut stories = read_all(config_dir, binding.0).await?;
    let Some(peer) = peer else { return Ok(stories) };
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let requester = status.transport_identity;
    let publications = match dispatch_list_publications(context, ListPublicationsInput { domain: binding.0 }).await {
        Ok(output) => output.records,
        Err(_) => return Ok(stories),
    };
    let keys: Vec<_> = publications
        .iter()
        .map(|record| record.publication.key)
        .collect();
    let mut origins = Vec::new();
    for key in &keys {
        if !origins.contains(&key.origin_owner_user) {
            origins.push(key.origin_owner_user);
        }
    }
    let targets = origin_machines(context, binding.0, &origins, &status.peers.admitted_remote_machines).await;
    let mut live = Vec::new();
    for target in targets {
        let response: Result<SharedStoriesListedOutput, _> = peer
            .call(
                target,
                "listSharedStories",
                ListSharedStoriesInput {
                    collective_domain: binding.0,
                    requester: requester.clone(),
                },
            )
            .await;
        let Ok(response) = response else { continue };
        for story in response.stories {
            let key = story.publication.publication.key;
            if key.domain != binding.0 || !keys.contains(&key) {
                continue;
            }
            let committed_height = story.publication.height.0;
            for record in story.publication.publication.records {
                live.push(received_story(key, record, committed_height));
            }
        }
    }
    for item in live {
        if let Some(existing) = stories
            .iter_mut()
            .find(|row| row.key == item.key && row.execution_id == item.execution_id)
        {
            existing.last_committed_height = item.last_committed_height;
        } else {
            stories.push(item);
        }
    }
    stories.sort_by(|left, right| {
        left.key.cmp(&right.key).then_with(|| {
            left.execution_id
                .to_string()
                .cmp(&right.execution_id.to_string())
        })
    });
    Ok(stories)
}

/// Fetches one committed record if needed, persists its named pin, then uses the normal decoder.
pub(crate) async fn open_received(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    key: ScopedPublicationKey,
    execution_id: FlowExecutionId,
) -> Result<ReceivedStoryRecord, ProjectError> {
    validate_binding(config_dir, key).await?;
    if let Some(row) = read_row(config_dir, key, execution_id).await? {
        if row.ready && pinned_root_exists(context, &row).await {
            return decode(config_dir, context, row).await;
        }
        mark_pending(config_dir, key, execution_id).await?;
    }
    let peer = peer.ok_or(ProjectError::SharedRecordPending)?;
    let row = fetch_and_store(config_dir, context, peer, key, execution_id).await?;
    decode(config_dir, context, row).await
}

/// Re-enters pending rows and repairs ready rows whose durable pin is missing.
pub(crate) async fn reconcile(config_dir: std::path::PathBuf, context: BusRpcContext, peer: Option<DelegationPeer>) {
    let Some(peer) = peer else { return };
    let rows = match read_all_rows(&config_dir).await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "received shared story startup scan deferred");
            return;
        }
    };
    for row in rows {
        if row.ready && pinned_root_exists(&context, &row).await {
            continue;
        }
        if let Err(error) = mark_pending(
            &config_dir,
            row.descriptor.key,
            row.descriptor.record.source_execution_id.0,
        )
        .await
        {
            tracing::warn!(%error, "received shared story state update deferred");
            continue;
        }
        if let Err(error) = fetch_and_store(
            &config_dir,
            &context,
            &peer,
            row.descriptor.key,
            row.descriptor.record.source_execution_id.0,
        )
        .await
        {
            tracing::warn!(%error, "received shared story recovery deferred");
        }
    }
}

async fn fetch_and_store(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: &DelegationPeer,
    key: ScopedPublicationKey,
    execution_id: FlowExecutionId,
) -> Result<Row, ProjectError> {
    let (domain, owner) = (key.domain, key.origin_owner_user);
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let requester = status.transport_identity;
    let local_machine_key = status.inventory.local.machine_key;
    let producers = origin_machines(context, domain, &[owner], &status.peers.admitted_remote_machines).await;
    for producer in producers {
        let listing: Result<SharedStoriesListedOutput, _> = peer
            .call(
                producer.clone(),
                "listSharedStories",
                ListSharedStoriesInput {
                    collective_domain: domain,
                    requester: requester.clone(),
                },
            )
            .await;
        let Ok(listing) = listing else { continue };
        if !listing
            .stories
            .iter()
            .any(|story| story.publication.publication.key == key)
        {
            continue;
        }
        let opened: Result<SharedStoryOpenedOutput, _> = peer
            .call(
                producer.clone(),
                "openSharedStory",
                OpenSharedStoryInput {
                    key,
                    requester: requester.clone(),
                },
            )
            .await;
        let Ok(opened) = opened else { continue };
        let descriptor = opened.story;
        if descriptor.publication.key != key {
            continue;
        }
        let Some(record) = descriptor
            .publication
            .records
            .iter()
            .find(|record| record.source_execution_id.0 == execution_id)
        else {
            continue;
        };
        let stored = StoredDescriptor {
            key,
            publisher: descriptor.publication.publisher,
            record: record.clone(),
            height: descriptor.committed_height.0,
        };
        let pin_name = pin_name(domain, owner, key, execution_id);
        let descriptor_bytes = serde_json::to_vec(&stored)?;
        insert_pending(config_dir, &stored, &descriptor_bytes, &pin_name).await?;

        let Some((envelope_reference, envelope_digest)) = select_envelope(&descriptor, record, &local_machine_key)
        else {
            continue;
        };
        let envelope_output: Result<SharedRecipientEnvelopeReadOutput, _> = peer
            .call(
                producer.clone(),
                "readSharedRecipientEnvelope",
                ReadSharedRecipientEnvelopeInput {
                    key,
                    requester: requester.clone(),
                    record_root: record.root,
                },
            )
            .await;
        let Ok(envelope_output) = envelope_output else { continue };
        if envelope_output.envelope_reference.as_slice() != envelope_reference.as_bytes()
            || envelope_output.envelope_digest.as_slice() != envelope_digest
        {
            return Err(ProjectError::SharedRecordMismatch);
        }
        let envelope: ContentEnvelope = serde_json::from_slice(&envelope_output.envelope_bytes)?;
        let root = ContentRoot::Raw(record.root.0.into());
        let address = producer
            .to_string()
            .parse()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?;
        if fetch_ciphertext_pin(context, ContentPeer(address), root, pin_name.clone())
            .await
            .is_err()
        {
            continue;
        }
        let envelopes = vec![envelope];
        mark_ready(config_dir, &stored, &envelopes, &pin_name).await?;
        return Ok(Row {
            descriptor: stored,
            envelopes,
            pin_name,
            ready: true,
        });
    }
    Err(ProjectError::SharedRecordPending)
}

fn select_envelope<'a>(
    descriptor: &'a SharedStoryDescriptor,
    record: &'a PublishedRecordRef,
    local_machine_key: &str,
) -> Option<(&'a str, &'a [u8])> {
    record
        .envelopes
        .iter()
        .find(|envelope| {
            hex(&envelope.target_machine.0).eq_ignore_ascii_case(local_machine_key)
                && envelope.certificate_revision == descriptor.certificate_revision
        })
        .map(|envelope| {
            (
                envelope.envelope_reference.as_str(),
                envelope.envelope_digest.0.as_slice(),
            )
        })
        .or_else(|| {
            descriptor.envelope_additions.iter().find_map(|envelope| {
                (envelope.record_root == record.root
                    && hex(&envelope.target_machine.0).eq_ignore_ascii_case(local_machine_key)
                    && envelope.certificate_revision == descriptor.certificate_revision)
                    .then_some((envelope.envelope_ref.as_str(), envelope.envelope_digest.0.as_slice()))
            })
        })
}

async fn decode(config_dir: &Path, context: &BusRpcContext, row: Row) -> Result<ReceivedStoryRecord, ProjectError> {
    let published = PublishedRecord {
        root: ContentRoot::Raw(row.descriptor.record.root.0.into()),
        execution_id: row.descriptor.record.source_execution_id.0,
        format_version: row.descriptor.record.format_version,
        envelopes: row.envelopes,
    };
    let columns = JobRecordStore::new(config_dir)
        .read_remote_columns(
            context,
            published,
            None,
            RecordReadContext::RetainedPublication,
            row.descriptor.record.source_flow_id.0,
            row.descriptor.record.source_execution_id.0,
        )
        .await?;
    Ok(ReceivedStoryRecord {
        columns,
        last_committed_height: row.descriptor.height,
    })
}

async fn pinned_root_exists(context: &BusRpcContext, row: &Row) -> bool {
    let root = ContentRoot::Raw(row.descriptor.record.root.0.into());
    if dispatch_read_content(
        context,
        ReadContentInput {
            hash: ContentHash(root.hash()),
        },
    )
    .await
    .is_err()
    {
        return false;
    }
    dispatch_pin_content(
        context,
        PinContentInput {
            tag: row.pin_name.clone(),
            root,
        },
    )
    .await
    .is_ok()
}

async fn fetch_ciphertext_pin(
    context: &BusRpcContext,
    peer: ContentPeer,
    root: ContentRoot,
    pin: String,
) -> Result<(), ProjectError> {
    match dispatch_fetch_content_from_peer(
        context,
        FetchContentFromPeerInput {
            peer,
            tag: pin.clone(),
            root,
        },
    )
    .await
    {
        Ok(output) if output.root == root => Ok(()),
        Ok(_) => {
            let _ = dispatch_unpin_content(context, UnpinContentInput { tag: pin }).await;
            Err(ProjectError::SharedRecordMismatch)
        }
        Err(error) => {
            let _ = dispatch_unpin_content(context, UnpinContentInput { tag: pin }).await;
            Err(ProjectError::Workspace(Box::new(WorkspaceError::RecordUnavailable(
                Box::new(error),
            ))))
        }
    }
}

/// Removes one row only after releasing its exclusively owned named pin.
pub(crate) async fn delete_received(
    config_dir: &Path,
    context: &BusRpcContext,
    key: ScopedPublicationKey,
    execution_id: FlowExecutionId,
) -> Result<(), ProjectError> {
    validate_binding(config_dir, key).await?;
    let Some(row) = read_row(config_dir, key, execution_id).await? else {
        return Ok(());
    };
    dispatch_unpin_content(context, UnpinContentInput { tag: row.pin_name })
        .await
        .map_err(|error| ProjectError::Workspace(Box::new(WorkspaceError::RecordUnavailable(Box::new(error)))))?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(key)?;
    let execution = execution_id.to_string();
    connection
        .execute(
            DELETE_SQL,
            (
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution.as_str(),
            ),
        )
        .await?;
    Ok(())
}

async fn read_binding(config_dir: &Path, project_id: &str) -> Result<(DomainId, UserId), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(READ_BINDING_SQL, (project_id,)).await?;
    let row = rows
        .next()
        .await?
        .ok_or(ProjectError::SharedRecordPending)?;
    if row.get::<String>(3)? != "enabled" {
        return Err(ProjectError::SharedRecordPending);
    }
    let domain = serde_json::from_str(&row.get::<String>(0)?)?;
    let owner = serde_json::from_str(&row.get::<String>(1)?)?;
    Ok((domain, owner))
}

async fn validate_binding(config_dir: &Path, key: ScopedPublicationKey) -> Result<(), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&key.domain)?;
    let mut rows = connection
        .query(VALIDATE_BINDING_SQL, (domain.as_str(),))
        .await?;
    rows.next()
        .await?
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    Ok(())
}

async fn read_all(config_dir: &Path, domain: DomainId) -> Result<Vec<ReceivedStory>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let domain = serde_json::to_string(&domain)?;
    let mut rows = connection
        .query(LIST_BINDING_ROWS_SQL, (domain.as_str(),))
        .await?;
    let mut stories = Vec::new();
    while let Some(row) = rows.next().await? {
        let descriptor = serde_json::from_slice::<StoredDescriptor>(&row.get::<Vec<u8>>(0)?)?;
        stories.push(ReceivedStory {
            key: descriptor.key,
            execution_id: descriptor.record.source_execution_id.0,
            flow_id: descriptor.record.source_flow_id.0,
            last_committed_height: u64::try_from(row.get::<i64>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?,
            cache_state: match row.get::<String>(2)?.as_str() {
                "ready" => ReceivedCacheState::Ready,
                "pending" => ReceivedCacheState::Pending,
                _ => ReceivedCacheState::Unavailable,
            },
            unseen: row.get::<i64>(4)? == 0,
            attestation: received_attestation(&descriptor.record.attestation, descriptor.key, &descriptor.record),
        });
    }
    Ok(stories)
}

async fn read_row(
    config_dir: &Path,
    key: ScopedPublicationKey,
    execution: FlowExecutionId,
) -> Result<Option<Row>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(key)?;
    let execution_text = execution.to_string();
    let mut rows = connection
        .query(
            READ_SQL,
            (
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution_text.as_str(),
            ),
        )
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let descriptor = serde_json::from_slice(&row.get::<Vec<u8>>(1)?)?;
    let envelopes = serde_json::from_slice(&row.get::<Vec<u8>>(2)?)?;
    Ok(Some(Row {
        descriptor,
        envelopes,
        pin_name: row.get(5)?,
        ready: row.get::<String>(4)? == "ready",
    }))
}

async fn read_all_rows(config_dir: &Path) -> Result<Vec<Row>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_ROWS_SQL, ()).await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        result.push(Row {
            descriptor: serde_json::from_slice(&row.get::<Vec<u8>>(0)?)?,
            envelopes: serde_json::from_slice(&row.get::<Vec<u8>>(1)?)?,
            pin_name: row.get(2)?,
            ready: row.get::<String>(3)? == "ready",
        });
    }
    Ok(result)
}

async fn mark_pending(
    config_dir: &Path,
    key: ScopedPublicationKey,
    execution: FlowExecutionId,
) -> Result<(), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(key)?;
    let execution = execution.to_string();
    connection
        .execute(
            MARK_PENDING_SQL,
            (
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution.as_str(),
            ),
        )
        .await?;
    Ok(())
}

async fn insert_pending(
    config_dir: &Path,
    descriptor: &StoredDescriptor,
    bytes: &[u8],
    pin: &str,
) -> Result<(), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(descriptor.key)?;
    let execution = descriptor.record.source_execution_id.0.to_string();
    let flow = descriptor.record.source_flow_id.0.to_string();
    let height = i64::try_from(descriptor.height).map_err(|_| ProjectError::TaskDataInvalid)?;
    connection
        .execute(
            INSERT_PENDING_SQL,
            (
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution.as_str(),
                flow.as_str(),
                bytes,
                &b"[]"[..],
                height,
                pin,
            ),
        )
        .await?;
    Ok(())
}

async fn mark_ready(
    config_dir: &Path,
    descriptor: &StoredDescriptor,
    envelopes: &[ContentEnvelope],
    pin: &str,
) -> Result<(), ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let values = key_params(descriptor.key)?;
    let execution = descriptor.record.source_execution_id.0.to_string();
    let data = serde_json::to_vec(envelopes)?;
    let height = i64::try_from(descriptor.height).map_err(|_| ProjectError::TaskDataInvalid)?;
    connection
        .execute(
            MARK_READY_SQL,
            (
                data.as_slice(),
                height,
                values.0.as_str(),
                values.1.as_str(),
                values.2.as_str(),
                values.3.as_str(),
                values.4.as_str(),
                execution.as_str(),
                pin,
            ),
        )
        .await?;
    Ok(())
}

fn received_story(key: ScopedPublicationKey, record: PublishedRecordRef, height: u64) -> ReceivedStory {
    let attestation = received_attestation(&record.attestation, key, &record);
    ReceivedStory {
        key,
        execution_id: record.source_execution_id.0,
        flow_id: record.source_flow_id.0,
        last_committed_height: height,
        cache_state: ReceivedCacheState::Pending,
        unseen: false,
        attestation,
    }
}

fn received_attestation(
    attestation: &RecordAttestation,
    key: ScopedPublicationKey,
    record: &PublishedRecordRef,
) -> ReceivedAttestation {
    match attestation {
        RecordAttestation::Unattested => ReceivedAttestation::Unattested,
        RecordAttestation::Reported { report, source_proof } => {
            let report = report.as_ref();
            let source_proof = source_proof.as_ref();
            let evidence = &report.body;
            let certificate = &source_proof.body;
            ReceivedAttestation::Reported {
                signature_valid: evidence.parquet_root == record.root
                    && evidence.flow_id.0 == record.source_flow_id.0
                    && evidence.execution_id.0 == record.source_execution_id.0
                    && evidence.user == key.origin_owner_user
                    && evidence.user == certificate.user
                    && evidence.reporting_machine == certificate.machine
                    && report.signer == certificate.machine_key
                    && verify_signed_body(report, evidence.domain)
                    && verify_signed_body(source_proof, evidence.domain),
            }
        }
    }
}

fn verify_signed_body<T: serde::Serialize + RegisteredTransaction>(body: &SignedBody<T>, domain: DomainId) -> bool {
    let mut message = Vec::new();
    message.extend_from_slice(T::PURPOSE.as_bytes());
    message.extend_from_slice(domain.as_bytes());
    if serde_json::to_writer(&mut message, &body.body).is_err() {
        return false;
    }
    let Ok(key) = VerifyingKey::from_bytes(&body.signer.0) else {
        return false;
    };
    key.verify_strict(&message, &Signature::from_bytes(&body.sig))
        .is_ok()
}

fn key_params(key: ScopedPublicationKey) -> Result<(String, String, String, String, String), ProjectError> {
    Ok((
        serde_json::to_string(&key.domain)?,
        serde_json::to_string(&key.origin_owner_user)?,
        uuid_text(key.source_project_id),
        uuid_text(key.source_ticket_id),
        uuid_text(key.operation_id),
    ))
}

fn pin_name(domain: DomainId, owner: UserId, key: ScopedPublicationKey, execution: FlowExecutionId) -> String {
    let mut value = String::from("yach-share/");
    value.push_str(&hex(&domain.0));
    value.push('/');
    value.push_str(&hex(&owner.0));
    value.push('-');
    value.push_str(&uuid_text(key.source_project_id));
    value.push('-');
    value.push_str(&uuid_text(key.source_ticket_id));
    value.push('-');
    value.push_str(&uuid_text(key.operation_id));
    value.push('/');
    value.push_str(&execution.to_string());
    value
}

fn uuid_text(bytes: [u8; 16]) -> String {
    Uuid::from_bytes(bytes).to_string()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        value.push(char::from(DIGITS[(byte >> 4) as usize]));
        value.push(char::from(DIGITS[(byte & 15) as usize]));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::migrations::apply_all_migrations;
    use aves::auth::Jwt;
    use aves::coordination::{BlobHash, CoordinationExecutionId, CoordinationFlowId, RecordAttestation, UserId};
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{MachineDomain, MachineError};
    use aves::utils::test_support::MockBus;
    use std::time::Duration;
    use tempfile::TempDir;
    use uuid::Uuid;

    async fn fixture() -> (TempDir, ScopedPublicationKey, StoredDescriptor, String) {
        let directory = TempDir::new().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let key = ScopedPublicationKey {
            domain: DomainId([1; 32]),
            origin_owner_user: UserId([2; 32]),
            source_project_id: [3; 16],
            source_ticket_id: [4; 16],
            operation_id: [5; 16],
        };
        let descriptor = StoredDescriptor {
            key,
            publisher: MachineId([6; 32]),
            record: PublishedRecordRef {
                source_flow_id: CoordinationFlowId(FlowId(Uuid::from_bytes([7; 16]))),
                source_execution_id: CoordinationExecutionId(FlowExecutionId(Uuid::from_bytes([8; 16]))),
                stage_number: 1,
                root: BlobHash([9; 32]),
                format_version: 5,
                attestation: RecordAttestation::Unattested,
                envelopes: Vec::new(),
            },
            height: 42,
        };
        let pin = pin_name(
            key.domain,
            key.origin_owner_user,
            key,
            descriptor.record.source_execution_id.0,
        );
        let connection = connect_database(&open_local_db(directory.path()).await.unwrap())
            .await
            .unwrap();
        let domain = serde_json::to_string(&key.domain).unwrap();
        let owner = serde_json::to_string(&key.origin_owner_user).unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('received', 'Received', 1)",
                (),
            )
            .await
            .unwrap();
        connection.execute(
            "INSERT INTO project_collective_bindings (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES ('received', ?1, ?2, 'fixture', 'enabled')",
            (domain.as_str(), owner.as_str()),
        ).await.unwrap();
        let bytes = serde_json::to_vec(&descriptor).unwrap();
        insert_pending(directory.path(), &descriptor, &bytes, &pin)
            .await
            .unwrap();
        (directory, key, descriptor, pin)
    }

    #[tokio::test]
    async fn cache_lists_and_validates_multiple_origins_on_one_collective() {
        let (directory, key, mut descriptor, _) = fixture().await;
        let mut member_key = key;
        member_key.origin_owner_user = UserId([11; 32]);
        descriptor.key = member_key;
        let execution = descriptor.record.source_execution_id.0;
        let pin = pin_name(key.domain, member_key.origin_owner_user, member_key, execution);
        let bytes = serde_json::to_vec(&descriptor).unwrap();
        insert_pending(directory.path(), &descriptor, &bytes, &pin)
            .await
            .unwrap();

        let stories = read_all(directory.path(), key.domain).await.unwrap();
        assert_eq!(stories.len(), 2);
        assert!(stories.iter().any(|story| story.key == key));
        assert!(stories.iter().any(|story| story.key == member_key));
        assert!(validate_binding(directory.path(), member_key).await.is_ok());
        assert!(
            read_row(directory.path(), member_key, execution)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn addition_only_machine_selects_current_revision() {
        use aves::coordination::{Height, PublicationEnvelopeRef, RecordHash, StoryPublished};

        let (_directory, key, stored, _pin) = fixture().await;
        let machine = MachineId([10; 32]);
        let mut descriptor = SharedStoryDescriptor {
            publication: StoryPublished {
                key,
                publisher: stored.publisher,
                records: vec![stored.record.clone()],
                digest: RecordHash([11; 32]),
            },
            committed_height: Height(42),
            certificate_revision: 8,
            envelope_additions: vec![PublicationEnvelopeRef {
                record_root: stored.record.root,
                recipient: UserId([12; 32]),
                target_machine: machine,
                certificate_revision: 8,
                envelope_ref: "new-machine".to_owned(),
                envelope_digest: RecordHash([13; 32]),
            }],
        };
        let record = &descriptor.publication.records[0];
        let selected = select_envelope(&descriptor, record, &hex(&machine.0)).unwrap();
        assert_eq!(selected.0, "new-machine");
        assert_eq!(selected.1, &[13; 32]);
        descriptor.certificate_revision = 9;
        assert!(select_envelope(&descriptor, &descriptor.publication.records[0], &hex(&machine.0)).is_none());
    }

    fn context() -> (BusRpcContext, MockBus) {
        let (sender, bus) = MockBus::new(8);
        (
            BusRpcContext::authenticated(sender, Jwt::from_opaque("received-story-test".to_owned())),
            bus,
        )
    }

    #[tokio::test]
    async fn interrupted_download_keeps_pending_row_and_retries_same_pin() {
        let (directory, key, descriptor, pin) = fixture().await;
        let root = ContentRoot::Raw(descriptor.record.root.0.into());
        let peer = ContentPeer(iroh::SecretKey::from_bytes(&[10; 32]).public());
        let (context, mut bus) = context();
        let expected_pin = pin.clone();
        let responder = tokio::spawn(async move {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            let MachineRequestPayload::FetchContentFromPeer { tag, .. } = request.payload else {
                panic!("expected fetch")
            };
            assert_eq!(tag, expected_pin);
            request
                .reply_to
                .send(Err(MachineError::ContentUnavailable))
                .unwrap();

            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::UnpinContent { .. }));
            request.reply_to.send(Ok(MachineResponse::Success)).unwrap();

            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            let MachineRequestPayload::FetchContentFromPeer { tag, .. } = request.payload else {
                panic!("expected retry")
            };
            assert_eq!(tag, expected_pin);
            request
                .reply_to
                .send(Ok(MachineResponse::ContentImported { root }))
                .unwrap();
        });
        assert!(
            fetch_ciphertext_pin(&context, peer, root, pin.clone())
                .await
                .is_err()
        );
        let row = read_row(directory.path(), key, descriptor.record.source_execution_id.0)
            .await
            .unwrap()
            .unwrap();
        assert!(!row.ready);
        assert_eq!(row.pin_name, pin);
        let retry_pin = pin_name(
            key.domain,
            key.origin_owner_user,
            key,
            descriptor.record.source_execution_id.0,
        );
        assert_eq!(retry_pin, row.pin_name);
        fetch_ciphertext_pin(
            &context,
            ContentPeer(iroh::SecretKey::from_bytes(&[10; 32]).public()),
            root,
            retry_pin,
        )
        .await
        .unwrap();
        responder.await.unwrap();
        assert!(
            read_row(directory.path(), key, descriptor.record.source_execution_id.0)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn ready_row_with_missing_pin_stays_pending_and_is_not_deleted() {
        let (directory, key, descriptor, pin) = fixture().await;
        mark_ready(&directory.path(), &descriptor, &[], &pin)
            .await
            .unwrap();
        let row = read_row(directory.path(), key, descriptor.record.source_execution_id.0)
            .await
            .unwrap()
            .unwrap();
        assert!(row.ready);
        let (context, mut bus) = context();
        let responder = tokio::spawn(async move {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
            request
                .reply_to
                .send(Err(MachineError::ContentUnavailable))
                .unwrap();
        });
        assert!(!pinned_root_exists(&context, &row).await);
        mark_pending(&directory.path(), key, descriptor.record.source_execution_id.0)
            .await
            .unwrap();
        responder.await.unwrap();
        let retained = read_row(directory.path(), key, descriptor.record.source_execution_id.0)
            .await
            .unwrap()
            .unwrap();
        assert!(!retained.ready);
        assert_eq!(retained.pin_name, pin);
    }

    #[tokio::test]
    async fn deleting_received_row_unpins_its_owned_tag() {
        let (directory, key, descriptor, pin) = fixture().await;
        mark_ready(&directory.path(), &descriptor, &[], &pin)
            .await
            .unwrap();
        let (context, mut bus) = context();
        let expected_pin = pin.clone();
        let responder = tokio::spawn(async move {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::UnpinContent { tag } if tag == expected_pin));
            request.reply_to.send(Ok(MachineResponse::Success)).unwrap();
        });
        delete_received(
            &directory.path(),
            &context,
            key,
            descriptor.record.source_execution_id.0,
        )
        .await
        .unwrap();
        responder.await.unwrap();
        assert!(
            read_row(directory.path(), key, descriptor.record.source_execution_id.0)
                .await
                .unwrap()
                .is_none()
        );
    }
}
