//! Phase-set and context-set drafts and saving sets straight into the user's Work.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::Connection;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::WorkshopResponse;
use super::types::{
    Attribution, LinkMode, LinkRow, LinkedStageSet, ROOM_PAYLOAD_VERSION, RoomPayload, SetPayload, StageDraftRow,
    StagePayload, StageStep, WorkItemState, WorkshopError, WorkshopRoom,
};
use crate::gate::{GatePolicySelection, ListPoliciesInput, QuorumPolicy, RoleScope, dispatch_list_policies};
use crate::tasks::StageTaskSetup;
use crate::ticket::{ChildSource, InteractiveConfig, StageDefinition, StageWorkspace, interactive_child};
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::database::open_local_db;
use aves::flow::GraphNode;

const INSERT_DRAFT: &str = include_str!("queries/insert_stage_draft.sql");
const UPDATE_DRAFT: &str = include_str!("queries/update_stage_draft.sql");
const LIST_DRAFTS: &str = include_str!("queries/list_stage_drafts.sql");
const CLOSE_DRAFT: &str = include_str!("queries/close_stage_draft.sql");
const ITEM: &str = include_str!("queries/accept_item.sql");
const INSERT_ITEM: &str = include_str!("queries/accept_insert_item.sql");
const UPDATE_ITEM: &str = include_str!("queries/accept_update_item.sql");
const INSERT_REVISION: &str = include_str!("queries/accept_insert_revision.sql");
const ACTIVE_LINK: &str = include_str!("queries/links_active.sql");
const SET_STATE: &str = include_str!("queries/set_work_item_state.sql");
const DRAFT_ITEM: &str = include_str!("queries/draft_work_item.sql");
const REACTIVATE_ITEM: &str = include_str!("queries/reactivate_work_item.sql");
const DELETE_DRAFTED_ITEM: &str = include_str!("queries/delete_drafted_work_item.sql");
const CURRENT_REVISION: &str = include_str!("queries/current_stage_revision.sql");
const LINKS_PENDING: &str = include_str!("queries/item_links_pending.sql");
const DETACH_LINKS: &str = include_str!("queries/detach_item_links.sql");

/// The stable identity of the built-in Just do it phase set.
pub const JUST_DO_IT_SET: Uuid = Uuid::from_u128(0x7961_6368_6a75_7374_646f_6974_0000_0001);

impl Actor {
    /// The built-in Just do it set, pinned for a ticket: created on first read with the chosen harness, and moved
    /// to `provider` as its next revision when one is given and differs.
    pub(super) async fn just_do_it_set(&self, provider: Option<String>) -> Result<LinkedStageSet, WorkshopError> {
        let item = JUST_DO_IT_SET.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(CURRENT_REVISION, (item.as_str(),)).await?;
        let current = match rows.next().await? {
            Some(row) => Some(RoomPayload::decode(&row.get::<String>(0)?)?),
            None => None,
        };
        drop(rows);
        let (mut payload, existing) = match current {
            Some(RoomPayload::Stages(payload)) => (payload, true),
            Some(_) => return Err(WorkshopError::InvalidInput),
            None => {
                let provider = match &provider {
                    Some(provider) => provider.clone(),
                    None => dispatch_get_user_state(&self.bus_context, GetUserStateInput {})
                        .await
                        .map_err(|_| WorkshopError::JustDoItProviderUnknown)?
                        .state
                        .first_touch
                        .selected_provider
                        .ok_or(WorkshopError::JustDoItProviderUnknown)?,
                };
                (just_do_it_payload(&provider)?, false)
            }
        };
        if !existing {
            let now = Utc::now().timestamp();
            let json = serde_json::to_string(&RoomPayload::Stages(payload.clone()))?;
            connection
                .execute(INSERT_ITEM, (item.as_str(), WorkshopRoom::Stages.as_str(), now))
                .await?;
            connection
                .execute(
                    INSERT_REVISION,
                    (
                        Uuid::new_v4().to_string(),
                        item.as_str(),
                        1_i64,
                        json,
                        i64::from(ROOM_PAYLOAD_VERSION),
                        None::<String>,
                        now,
                    ),
                )
                .await?;
            let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        } else if let Some(provider) = provider
            && just_do_it_provider(&payload).as_deref() != Some(provider.as_str())
        {
            payload = just_do_it_payload(&provider)?;
            self.save_stage_set(None, Some(JUST_DO_IT_SET), payload.clone().into(), None)
                .await?;
        }
        Ok(LinkedStageSet {
            work_item_id: item,
            revision: 0,
            name: payload.name,
            stages: payload
                .stages
                .into_iter()
                .map(|stage| StageDefinition {
                    merge_back: stage.merge_back.map(Box::new),
                    commit_preparation: stage.commit_preparation,
                    name: stage.name,
                    child: ChildSource::Pinned {
                        definition: stage.child,
                        provenance: None,
                    },
                    gate: stage.gate,
                    task: stage.task,
                    workspace: stage.workspace,
                    workbook: stage.workbook.map(Box::new),
                    global_workbooks: stage.global_workbooks,
                    review_schema_id: stage.review_schema_id,
                })
                .collect(),
            publication: None,
        })
    }
    /// Create or update an open draft; a ready draft must carry complete shapes.
    pub(super) async fn propose_stage_draft(
        &self,
        draft_id: Option<Uuid>,
        request: String,
        shapes: Vec<SetPayload>,
        ready: bool,
        work_item_id: Option<Uuid>,
        attribution: Attribution,
    ) -> Result<StageDraftRow, WorkshopError> {
        let first = shapes.first().map(std::mem::discriminant);
        let room = shapes.first().map(SetPayload::room);
        let shapes_valid = room.is_some()
            && shapes.iter().all(|shape| {
                Some(std::mem::discriminant(shape)) == first
                    && shape.payload_version() == ROOM_PAYLOAD_VERSION
                    && (!ready || shape.is_complete())
            });
        if request.trim().is_empty() || !shapes_valid {
            return Err(WorkshopError::InvalidInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if let Some(item) = work_item_id {
            let mut rows = connection.query(ITEM, (item.to_string(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            let item_room: String = row.get(0)?;
            if Some(item_room.as_str()) != room.map(WorkshopRoom::as_str) {
                return Err(WorkshopError::InvalidInput);
            }
        }
        let id = draft_id.unwrap_or_else(Uuid::new_v4).to_string();
        let shapes_json = serde_json::to_string(&shapes)?;
        let attribution_json = serde_json::to_string(&attribution)?;
        let item = work_item_id.map(|item| item.to_string());
        let now = Utc::now().timestamp();
        let values = (
            id.as_str(),
            request.as_str(),
            shapes_json.as_str(),
            i64::from(ready),
            item.as_deref(),
            attribution_json.as_str(),
            now,
        );
        let changed = if draft_id.is_some() {
            connection.execute(UPDATE_DRAFT, values).await?
        } else {
            connection.execute(INSERT_DRAFT, values).await?
        };
        if changed != 1 {
            return Err(WorkshopError::NotFound);
        }
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        self.read_stage_drafts(Some(&id))
            .await?
            .into_iter()
            .next()
            .ok_or(WorkshopError::NotFound)
    }

    pub(super) async fn list_stage_drafts(&self) -> Result<Vec<StageDraftRow>, WorkshopError> {
        self.read_stage_drafts(None).await
    }

    async fn read_stage_drafts(&self, id: Option<&str>) -> Result<Vec<StageDraftRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_DRAFTS, (id,)).await?;
        let mut drafts = Vec::new();
        while let Some(row) = rows.next().await? {
            drafts.push(StageDraftRow {
                id: row.get(0)?,
                request: row.get(1)?,
                shapes: serde_json::from_str(&row.get::<String>(2)?)?,
                ready: row.get::<i64>(3)? != 0,
                work_item_id: row.get(4)?,
                attribution: serde_json::from_str(&row.get::<String>(5)?)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            });
        }
        Ok(drafts)
    }

    pub(super) async fn dismiss_stage_draft(&self, draft_id: Uuid) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = draft_id.to_string();
        let deleted = connection
            .execute(DELETE_DRAFTED_ITEM, (id.as_str(),))
            .await?;
        let changed = connection
            .execute(CLOSE_DRAFT, (id.as_str(), "dismissed", Utc::now().timestamp()))
            .await?;
        if changed != 1 {
            return Err(WorkshopError::NotFound);
        }
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        if deleted > 0 {
            let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        }
        Ok(())
    }

    /// Take a saved set out of the library into an open draft of its current revision, detaching its links.
    pub(super) async fn move_stage_set_to_drafts(&self, work_item_id: Uuid) -> Result<StageDraftRow, WorkshopError> {
        if work_item_id == JUST_DO_IT_SET {
            return Err(WorkshopError::BuiltInSet);
        }
        let item = work_item_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = transaction
            .query(CURRENT_REVISION, (item.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        let (request, payload) = match RoomPayload::decode(&row.get::<String>(0)?)? {
            RoomPayload::Stages(payload) => (payload.name.clone(), SetPayload::Stages(payload)),
            _ => return Err(WorkshopError::InvalidInput),
        };
        drop(rows);
        Self::detach_item_links(&transaction, &item).await?;
        if transaction.execute(DRAFT_ITEM, (item.as_str(),)).await? != 1 {
            return Err(WorkshopError::InvalidTransition);
        }
        let draft = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        let shapes = serde_json::to_string(&[&payload])?;
        let attribution = serde_json::to_string(&Attribution {
            session_id: None,
            provider: None,
            agent: None,
        })?;
        transaction
            .execute(
                INSERT_DRAFT,
                (
                    draft.as_str(),
                    request.as_str(),
                    shapes.as_str(),
                    1_i64,
                    Some(item.as_str()),
                    attribution.as_str(),
                    now,
                ),
            )
            .await?;
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        self.read_stage_drafts(Some(&draft))
            .await?
            .into_iter()
            .next()
            .ok_or(WorkshopError::NotFound)
    }

    /// Archive (detaching its links) or restore a saved set; `from` must be its current state.
    pub(super) async fn change_stage_set_state(
        &self,
        work_item_id: Uuid,
        from: WorkItemState,
        to: WorkItemState,
    ) -> Result<(), WorkshopError> {
        if work_item_id == JUST_DO_IT_SET {
            return Err(WorkshopError::BuiltInSet);
        }
        let item = work_item_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        if to == WorkItemState::Archived {
            Self::detach_item_links(&transaction, &item).await?;
        }
        if transaction
            .execute(SET_STATE, (item.as_str(), from.as_str(), to.as_str()))
            .await?
            != 1
        {
            return Err(WorkshopError::InvalidTransition);
        }
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        if to == WorkItemState::Archived {
            let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        }
        Ok(())
    }

    /// Detach every live project link of `item`; refuses while a link is still applying a revision.
    pub(super) async fn detach_item_links(connection: &Connection, item: &str) -> Result<(), WorkshopError> {
        let mut rows = connection.query(LINKS_PENDING, (item,)).await?;
        let pending = match rows.next().await? {
            Some(row) => row.get::<i64>(0)?,
            None => 0,
        };
        drop(rows);
        if pending > 0 {
            return Err(WorkshopError::ApplicationPending);
        }
        connection
            .execute(DETACH_LINKS, (item, Utc::now().timestamp()))
            .await?;
        Ok(())
    }

    /// Save a set as a new item or the next revision without a trial, closing its draft and optionally linking it.
    pub(super) async fn save_stage_set(
        &self,
        draft_id: Option<Uuid>,
        work_item_id: Option<Uuid>,
        mut payload: SetPayload,
        project_id: Option<String>,
    ) -> Result<(Uuid, i64, Option<LinkRow>), WorkshopError> {
        if !payload.is_complete() {
            return Err(WorkshopError::InvalidInput);
        }
        validate_merge_back(&payload)?;
        let SetPayload::Stages(stages) = &mut payload;
        if stages
            .stages
            .iter()
            .any(|stage| matches!(stage.gate, GatePolicySelection::Quorum { .. }))
        {
            let mut policies = dispatch_list_policies(
                &self.bus_context,
                ListPoliciesInput {
                    scope: RoleScope::Global,
                },
            )
            .await
            .map_err(|_| WorkshopError::ChannelReceive)?
            .policies;
            if let Some(project_id) = &project_id {
                policies.extend(
                    dispatch_list_policies(
                        &self.bus_context,
                        ListPoliciesInput {
                            scope: RoleScope::Project {
                                project_id: project_id.clone(),
                            },
                        },
                    )
                    .await
                    .map_err(|_| WorkshopError::ChannelReceive)?
                    .policies,
                );
            }
            embed_policies(stages, &policies)?;
        }
        let room = payload.room();
        let payload_json = serde_json::to_string(
            &payload
                .into_room_payload()
                .ok_or(WorkshopError::InvalidInput)?,
        )?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let now = Utc::now().timestamp();
        let item = work_item_id.unwrap_or_else(Uuid::new_v4);
        let id = item.to_string();
        let revision = if work_item_id.is_some() {
            let mut rows = transaction.query(ITEM, (id.as_str(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            if row.get::<String>(0)? != room.as_str() {
                return Err(WorkshopError::InvalidInput);
            }
            let previous: i64 = row.get(1)?;
            drop(rows);
            let next = previous.checked_add(1).ok_or(WorkshopError::InvalidInput)?;
            if transaction
                .execute(UPDATE_ITEM, (id.as_str(), next, previous))
                .await?
                != 1
            {
                return Err(WorkshopError::StaleRevision);
            }
            transaction.execute(REACTIVATE_ITEM, (id.as_str(),)).await?;
            next
        } else {
            transaction
                .execute(INSERT_ITEM, (id.as_str(), room.as_str(), now))
                .await?;
            1
        };
        transaction
            .execute(
                INSERT_REVISION,
                (
                    Uuid::new_v4().to_string(),
                    id.as_str(),
                    revision,
                    payload_json,
                    i64::from(ROOM_PAYLOAD_VERSION),
                    None::<String>,
                    now,
                ),
            )
            .await?;
        if let Some(draft) = draft_id
            && transaction
                .execute(CLOSE_DRAFT, (draft.to_string(), "saved", now))
                .await?
                != 1
        {
            return Err(WorkshopError::NotFound);
        }
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        if work_item_id.is_some() {
            self.mark_links_pending(item, revision).await;
        }
        let link = match project_id {
            None => None,
            Some(project) => Some(
                self.ensure_stage_link(item, project, revision, room)
                    .await?,
            ),
        };
        Ok((item, revision, link))
    }

    /// Link the set to a project, or return the existing link, which already follows new revisions.
    async fn ensure_stage_link(
        &self,
        item: Uuid,
        project: String,
        revision: i64,
        room: WorkshopRoom,
    ) -> Result<LinkRow, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(ACTIVE_LINK, (item.to_string(), project.as_str()))
            .await?;
        let existing: Option<String> = match rows.next().await? {
            Some(row) => Some(row.get(0)?),
            None => None,
        };
        drop(rows);
        match existing {
            Some(id) => self
                .list_links(Some(&project), Some(room))
                .await?
                .into_iter()
                .find(|link| link.id == id)
                .ok_or(WorkshopError::NotFound),
            None => {
                self.link_work(item, project, revision, LinkMode::Linked)
                    .await
            }
        }
    }
}

/// Freeze the selected registry policies before writing a revision.
fn embed_policies(payload: &mut StagePayload, policies: &[QuorumPolicy]) -> Result<(), WorkshopError> {
    for stage in &mut payload.stages {
        if let GatePolicySelection::Quorum {
            policy_id,
            question,
            policy,
        } = &mut stage.gate
        {
            if question
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                return Err(WorkshopError::InvalidInput);
            }
            let selected = policies
                .iter()
                .find(|candidate| candidate.id == *policy_id)
                .ok_or(WorkshopError::InvalidInput)?;
            if selected.rules.is_empty() {
                return Err(WorkshopError::InvalidInput);
            }
            *policy = Some(Box::new(selected.clone()));
        }
    }
    Ok(())
}

/// One interactive session on the harness's default agent, in the project folder, then a gate the user opens.
fn just_do_it_payload(provider: &str) -> Result<StagePayload, WorkshopError> {
    let config = InteractiveConfig {
        new_chat: None,
        provider: provider.to_owned(),
        subject: None,
        tooling: Default::default(),
        response_id: None,
    };
    let child = interactive_child(JUST_DO_IT_NAME, &config).map_err(|_| WorkshopError::InvalidInput)?;
    Ok(StagePayload {
        payload_version: ROOM_PAYLOAD_VERSION,
        name: JUST_DO_IT_NAME.to_owned(),
        stages: vec![StageStep {
            name: Some(JUST_DO_IT_NAME.to_owned()),
            child,
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workspace: StageWorkspace::User,
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            merge_back: None,
            commit_preparation: None,
        }],
        publication: None,
    })
}

/// The harness the set's interactive phase runs on, if it still has one.
fn just_do_it_provider(payload: &StagePayload) -> Option<String> {
    let stage = payload.stages.first()?;
    let GraphNode::Leaf { node } = &stage.child.graph.root else {
        return None;
    };
    node.configuration
        .get("provider")?
        .as_str()
        .map(str::to_owned)
}

/// The built-in set's stored name; a stable value, not display text.
const JUST_DO_IT_NAME: &str = "Just do it";

/// Refuse incomplete or user-folder merge-back configuration before saving.
fn validate_merge_back(payload: &SetPayload) -> Result<(), WorkshopError> {
    let SetPayload::Stages(payload) = payload;
    for stage in &payload.stages {
        let Some(config) = stage.merge_back.as_ref().filter(|config| config.enabled) else {
            continue;
        };
        if stage.workspace == StageWorkspace::User
            || config.commands.is_empty()
            || config
                .commands
                .iter()
                .any(|command| command.trim().is_empty())
            || (!config.provider.is_empty() && config.provider.trim().is_empty())
            || (!config.agent.is_empty() && config.agent.trim().is_empty())
            || (config.provider.is_empty() && !config.agent.is_empty())
            || (config.team_leader && config.agent.is_empty())
            || config.prompt.trim().is_empty()
        {
            return Err(WorkshopError::InvalidInput);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SetPayload, StageWorkspace, WorkshopError, embed_policies, just_do_it_payload, validate_merge_back};
    use crate::gate::{CombinationMode, GatePolicySelection, QuorumPolicy, QuorumRule, RoleScope};
    use crate::ticket::MergeBackConfig;

    fn quorum_policy() -> QuorumPolicy {
        QuorumPolicy {
            id: "review".into(),
            scope: RoleScope::Global,
            mode: CombinationMode::And,
            revision: 1,
            rules: vec![QuorumRule {
                role_id: "reviewer".into(),
                required_approvals: 1,
            }],
        }
    }

    fn quorum_payload(question: Option<&str>) -> super::StagePayload {
        let mut payload = just_do_it_payload("provider").unwrap();
        payload.stages[0].gate = GatePolicySelection::Quorum {
            policy_id: "review".into(),
            question: question.map(str::to_owned),
            policy: None,
        };
        payload
    }

    #[test]
    fn quorum_embed_freezes_each_revision() {
        let mut first = quorum_payload(Some("Ready?"));
        let mut policy = quorum_policy();
        embed_policies(&mut first, &[policy.clone()]).unwrap();
        let mut second = first.clone();
        policy.revision = 2;
        embed_policies(&mut second, &[policy.clone()]).unwrap();
        let GatePolicySelection::Quorum {
            question,
            policy: Some(old),
            ..
        } = &first.stages[0].gate
        else {
            panic!()
        };
        assert_eq!(question.as_deref(), Some("Ready?"));
        assert_eq!(old.revision, 1);
        let GatePolicySelection::Quorum { policy: Some(new), .. } = &second.stages[0].gate else {
            panic!()
        };
        assert_eq!(new.as_ref(), &policy);
    }

    #[test]
    fn quorum_embed_rejects_missing_question_policy_and_rules() {
        for question in [None, Some("  ")] {
            assert!(matches!(
                embed_policies(&mut quorum_payload(question), &[quorum_policy()]),
                Err(WorkshopError::InvalidInput)
            ));
        }
        assert!(matches!(
            embed_policies(&mut quorum_payload(Some("Ready?")), &[]),
            Err(WorkshopError::InvalidInput)
        ));
        let mut empty = quorum_policy();
        empty.rules.clear();
        assert!(matches!(
            embed_policies(&mut quorum_payload(Some("Ready?")), &[empty]),
            Err(WorkshopError::InvalidInput)
        ));
    }

    #[test]
    fn embedding_leaves_user_open_unchanged() {
        let mut payload = just_do_it_payload("provider").unwrap();
        let original = payload.clone();
        embed_policies(&mut payload, &[]).unwrap();
        assert_eq!(payload, original);
    }

    fn payload() -> SetPayload {
        let mut payload = just_do_it_payload("provider").unwrap();
        payload.stages[0].workspace = StageWorkspace::Agent;
        payload.stages[0].merge_back = Some(MergeBackConfig {
            enabled: true,
            interpreter: "sh".into(),
            commands: vec!["command".into()],
            provider: "provider".into(),
            agent: "agent".into(),
            team_leader: false,
            config_overrides: Default::default(),
            prompt: "prompt".into(),
        });
        SetPayload::Stages(payload)
    }

    #[test]
    fn enabled_merge_back_rejects_empty_fields() {
        for field in 0..5 {
            let mut input = payload();
            let SetPayload::Stages(stages) = &mut input;
            let config = stages.stages[0].merge_back.as_mut().unwrap();
            match field {
                0 => config.commands.clear(),
                1 => config.commands.push("  ".into()),
                2 => config.agent = " ".into(),
                3 => config.provider = " ".into(),
                _ => config.prompt = " ".into(),
            }
            assert!(matches!(validate_merge_back(&input), Err(WorkshopError::InvalidInput)));
        }
    }

    #[test]
    fn merge_back_accepts_provider_and_phase_defaults() {
        let mut input = payload();
        let SetPayload::Stages(stages) = &mut input;
        stages.stages[0].merge_back.as_mut().unwrap().agent.clear();
        assert!(validate_merge_back(&input).is_ok());
        let SetPayload::Stages(stages) = &mut input;
        stages.stages[0]
            .merge_back
            .as_mut()
            .unwrap()
            .provider
            .clear();
        assert!(validate_merge_back(&input).is_ok());
    }

    #[test]
    fn enabled_merge_back_rejects_user_workspace() {
        let mut input = payload();
        let SetPayload::Stages(stages) = &mut input;
        stages.stages[0].workspace = StageWorkspace::User;
        assert!(matches!(validate_merge_back(&input), Err(WorkshopError::InvalidInput)));
    }

    #[test]
    fn absent_and_disabled_merge_back_pass_unchanged() {
        let mut input = payload();
        assert!(validate_merge_back(&input).is_ok());
        let SetPayload::Stages(stages) = &mut input;
        stages.stages[0].workspace = StageWorkspace::User;
        let config = stages.stages[0].merge_back.as_mut().unwrap();
        config.enabled = false;
        config.commands.clear();
        config.agent.clear();
        config.prompt.clear();
        assert!(validate_merge_back(&input).is_ok());
        let SetPayload::Stages(stages) = &mut input;
        stages.stages[0].merge_back = None;
        assert!(validate_merge_back(&input).is_ok());
    }
}
