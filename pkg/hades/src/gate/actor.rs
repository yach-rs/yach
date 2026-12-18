use std::{collections::BTreeSet, path::PathBuf};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::debate::{DebateBindingState, DebateOutcomeKind, decode};
use super::messages::{GateBroadcast, GateRequest, GateRequestPayload, GateResponse};
use super::policy::{
    CombinationMode, GateIdentity, GatePolicySelection, PolicyOutcome, QuorumPolicy, QuorumRule, RoleMembership,
    RoleScope, evaluate_policy,
};
use super::types::{
    ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateError, GateEvaluation, GateOpening, GateProgress,
    GateRole, GateVote, OpeningBasis, OpeningEvidence, StageOutcomeEvidence, StageRunBasis, VoteDecision, decision_id,
    decode_stage, encode_stage, recorded_at,
};
use super::{INSERT_DECISION_SQL, LIST_DECISIONS_SQL};

const UNLOCK_CANDIDATES_SQL: &str = include_str!("queries/unlock_candidates.sql");
const INSERT_OVERRIDE_OPENING_SQL: &str = include_str!("queries/insert_override_opening.sql");
const INSTANCE_EXECUTION_SQL: &str = include_str!("queries/instance_execution.sql");
const UPSERT_INSTANCE: &str = include_str!("queries/upsert_instance.sql");
const LOAD_INSTANCE: &str = include_str!("queries/load_instance.sql");
const READ_DEBATE_BINDING: &str = include_str!("queries/read_debate_binding.sql");
const LOAD_ACTIVE_INSTANCE: &str = include_str!("queries/load_active_instance.sql");
const IS_OPEN: &str = include_str!("queries/is_open.sql");
const USER_OPEN_DECISION: &str = include_str!("queries/user_open_decision.sql");
const LATEST_USER_VOTE: &str = include_str!("queries/latest_user_vote.sql");
const INSERT_OPENING: &str = include_str!("queries/insert_opening.sql");
const LOAD_POLICY: &str = include_str!("queries/load_policy.sql");
const LOAD_POLICY_RULES: &str = include_str!("queries/load_policy_rules.sql");
const LOAD_ROLES: &str = include_str!("queries/load_roles.sql");
const AGENT_TARGET: &str = include_str!("queries/agent_decision_target.sql");
const AGENT_ROLE: &str = include_str!("queries/agent_vote_role.sql");
const INSERT_VOTE: &str = include_str!("queries/insert_vote.sql");
const LOAD_OPENING: &str = include_str!("queries/load_opening.sql");
const LOAD_COUNTED_VOTE: &str = include_str!("queries/load_counted_vote.sql");
const UPSERT_ROLE: &str = include_str!("queries/upsert_role.sql");
const READ_ROLE: &str = include_str!("queries/read_role.sql");
const DELETE_ROLE: &str = include_str!("queries/delete_role.sql");
const ROLE_IN_USE: &str = include_str!("queries/role_in_use.sql");
const INSERT_ASSIGNMENT: &str = include_str!("queries/insert_assignment.sql");
const DELETE_ASSIGNMENT: &str = include_str!("queries/delete_assignment.sql");
const DELETE_ROLE_ASSIGNMENTS: &str = include_str!("queries/delete_role_assignments.sql");
const ROLE_MEMBER_LIST: &str = include_str!("queries/role_member_list.sql");
const AFFECTED_INSTANCES: &str = include_str!("queries/affected_instances_for_role.sql");
const UPSERT_POLICY: &str = include_str!("queries/upsert_policy.sql");
const DELETE_POLICY_RULES: &str = include_str!("queries/delete_policy_rules.sql");
const INSERT_POLICY_RULE: &str = include_str!("queries/insert_policy_rule.sql");
const DELETE_POLICY: &str = include_str!("queries/delete_policy.sql");
const POLICY_IN_USE: &str = include_str!("queries/policy_in_use.sql");
const AFFECTED_POLICY_INSTANCES: &str = include_str!("queries/affected_instances_for_policy.sql");
const LIST_ROLE_IDS: &str = include_str!("queries/list_role_ids.sql");
const LIST_POLICY_IDS: &str = include_str!("queries/list_policy_ids.sql");
const INSTANCE_VOTE_HISTORY: &str = include_str!("queries/instance_vote_history.sql");
const ENSURE_HUMAN_ROLE: &str = include_str!("queries/ensure_human_role.sql");
const HUMAN_ROLE_NAME: &str = "Human";

/// Single owner of durable Gate decision history and policy evaluation.
pub(super) struct Actor {
    pub(super) config_dir: PathBuf,
    requests: mpsc::Receiver<GateRequest>,
    pub(super) broadcasts: mpsc::Sender<GateBroadcast>,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        requests: mpsc::Receiver<GateRequest>,
        broadcasts: mpsc::Sender<GateBroadcast>,
    ) -> Self {
        Self {
            config_dir,
            requests,
            broadcasts,
        }
    }

    async fn handle_message(&mut self, payload: GateRequestPayload) -> Result<GateResponse, GateError> {
        match payload {
            GateRequestPayload::VerifyDebate {
                ticket_id,
                stage_number,
                execution_id,
            } => {
                let evaluation = self
                    .verify_debate(ticket_id, stage_number, execution_id)
                    .await?;
                Ok(GateResponse::DebateVerified { evaluation })
            }
            GateRequestPayload::ReadDebateBindingForRoom { room_id } => {
                let binding = self.read_debate_binding_for_room(&room_id).await?;
                Ok(GateResponse::DebateBindingForRoomRead { binding })
            }
            GateRequestPayload::RecordDebateBinding {
                ticket_id,
                stage_number,
                execution_id,
                write,
            } => {
                let binding = self
                    .record_debate_binding(ticket_id, stage_number, execution_id, write)
                    .await?;
                Ok(GateResponse::DebateBindingRecorded { binding })
            }
            GateRequestPayload::ReadDebateBinding { by } => {
                let binding = self.read_debate_binding(by).await?;
                Ok(GateResponse::DebateBindingRead { binding })
            }
            GateRequestPayload::CastAgentVote { .. } => Err(GateError::IdentityUnresolved),
            GateRequestPayload::AttributedAgentVote {
                ticket_id,
                stage_number,
                execution_id,
                decision,
                reason,
                attribution,
            } => {
                let vote = GateVote {
                    vote_id: decision_id(),
                    ticket_id,
                    stage_number,
                    execution_id,
                    identity: GateIdentity::Agent {
                        provider: attribution.agent_provider,
                        name: attribution.agent_name,
                    },
                    decision,
                    reason,
                    discuss_session_id: Some(attribution.discuss_session_id),
                    node_execution_id: attribution.node_execution_id,
                    request_correlation: None,
                    recorded_at: recorded_at()?,
                };
                self.record_vote(vote, false).await
            }
            GateRequestPayload::CastUserVote {
                ticket_id,
                stage_number,
                execution_id,
                decision,
                reason,
            } => {
                let vote = GateVote {
                    vote_id: decision_id(),
                    ticket_id,
                    stage_number,
                    execution_id,
                    identity: GateIdentity::User,
                    decision,
                    reason,
                    discuss_session_id: None,
                    node_execution_id: None,
                    request_correlation: None,
                    recorded_at: recorded_at()?,
                };
                self.record_vote(vote, false).await
            }
            GateRequestPayload::RecordReviewVote {
                ticket_id,
                stage_number,
                execution_id,
                decision,
                request_correlation,
                decided_at,
            } => {
                let vote = GateVote {
                    vote_id: decision_id(),
                    ticket_id,
                    stage_number,
                    execution_id,
                    identity: GateIdentity::User,
                    decision,
                    reason: None,
                    discuss_session_id: None,
                    node_execution_id: None,
                    request_correlation: Some(request_correlation),
                    recorded_at: decided_at,
                };
                self.record_vote(vote, false).await
            }
            GateRequestPayload::EvaluateGate {
                project_id,
                selection,
                evidence,
            } => {
                let evaluation = self.evaluate(project_id, selection, evidence).await?;
                Ok(GateResponse::GateEvaluated { evaluation })
            }
            GateRequestPayload::ListDecisions {
                ticket_id,
                stage_number,
            } => {
                let decisions = self.list_decisions(&ticket_id, stage_number).await?;
                let (opening, counted_votes) = self.list_opening(&ticket_id, stage_number).await?;
                Ok(GateResponse::GateDecisionsListed {
                    decisions,
                    opening,
                    counted_votes,
                })
            }
            GateRequestPayload::ListUnlockCandidates { after } => {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection.query(UNLOCK_CANDIDATES_SQL, (after,)).await?;
                let mut candidates = Vec::new();
                while let Some(row) = rows.next().await? {
                    candidates.push((
                        row.get(0)?,
                        row.get(1)?,
                        decode_stage(row.get(2)?)?,
                        DecisionKind::parse(&row.get::<String>(3)?)?,
                    ));
                }
                Ok(GateResponse::UnlockCandidatesListed { candidates })
            }
            GateRequestPayload::Approve {
                ticket_id,
                stage_number,
                basis,
            } => {
                if basis.ticket_id != ticket_id || basis.stage_number != stage_number {
                    return Err(GateError::BasisMismatch);
                }
                let decision = self
                    .record_decision(
                        ticket_id.clone(),
                        stage_number,
                        DecisionKind::Approval,
                        DecisionSigner::User,
                        Some(basis.clone()),
                    )
                    .await?;
                let vote = GateVote {
                    vote_id: decision_id(),
                    ticket_id,
                    stage_number,
                    execution_id: basis.execution_id,
                    identity: GateIdentity::User,
                    decision: VoteDecision::Yes,
                    reason: None,
                    discuss_session_id: None,
                    node_execution_id: None,
                    request_correlation: None,
                    recorded_at: recorded_at()?,
                };
                self.record_vote(vote, true).await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::OverrideGate {
                ticket_id,
                stage_number,
            } => {
                let decision = self
                    .record_decision(
                        ticket_id,
                        stage_number,
                        DecisionKind::Override,
                        DecisionSigner::User,
                        None,
                    )
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::UpsertRole { scope, role_id, name } => {
                let role = self.upsert_role(scope, role_id, name).await?;
                self.policies_changed().await;
                Ok(GateResponse::GateRoleUpserted { role })
            }
            GateRequestPayload::DeleteRole { role_id } => {
                self.delete_role(&role_id).await?;
                self.policies_changed().await;
                Ok(GateResponse::GateRoleDeleted { role_id })
            }
            GateRequestPayload::AssignRole {
                role_id,
                agent_provider,
                agent_name,
            } => {
                self.change_assignment(&role_id, &agent_provider, &agent_name, true)
                    .await?;
                self.policies_changed().await;
                Ok(GateResponse::GateRoleAssigned {
                    role_id,
                    agent_provider,
                    agent_name,
                })
            }
            GateRequestPayload::UnassignRole {
                role_id,
                agent_provider,
                agent_name,
            } => {
                self.change_assignment(&role_id, &agent_provider, &agent_name, false)
                    .await?;
                self.policies_changed().await;
                Ok(GateResponse::GateRoleUnassigned {
                    role_id,
                    agent_provider,
                    agent_name,
                })
            }
            GateRequestPayload::UpsertPolicy {
                policy_id,
                scope,
                mode,
                rules,
            } => {
                let policy = self.upsert_policy(policy_id, scope, mode, rules).await?;
                self.policies_changed().await;
                Ok(GateResponse::GatePolicyUpserted { policy })
            }
            GateRequestPayload::DeletePolicy { policy_id } => {
                self.delete_policy(&policy_id).await?;
                self.policies_changed().await;
                Ok(GateResponse::GatePolicyDeleted { policy_id })
            }
            GateRequestPayload::ListRoles { scope } => Ok(GateResponse::GateRolesListed {
                roles: self.list_roles(&scope).await?,
            }),
            GateRequestPayload::ListPolicies { scope } => Ok(GateResponse::GatePoliciesListed {
                policies: self.list_policies(&scope).await?,
            }),
            GateRequestPayload::ValidatePolicySelection { project_id, selection } => {
                self.validate_selection(&project_id, &selection).await?;
                Ok(GateResponse::PolicySelectionValid {})
            }
            GateRequestPayload::ReadGateProgress {
                ticket_id,
                stage_number,
            } => Ok(GateResponse::GateProgressRead {
                progress: self.read_progress(&ticket_id, stage_number).await?,
            }),
        }
    }

    /// Announces that a role, an assignment or a policy changed; a send failure is ignored like every Gate event.
    async fn policies_changed(&self) {
        let _ = self.broadcasts.send(GateBroadcast::PoliciesChanged).await;
    }

    async fn upsert_role(&self, scope: RoleScope, role_id: String, name: String) -> Result<GateRole, GateError> {
        check_mutable_role(&role_id)?;
        if role_id.trim().is_empty()
            || name.trim().is_empty()
            || matches!(&scope, RoleScope::Project { project_id } if project_id.trim().is_empty())
        {
            return Err(GateError::InvalidRoleInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        if let Some(role) = read_role(&transaction, &role_id).await?
            && role.scope != scope
        {
            return Err(GateError::ScopeMismatch);
        }
        let (kind, project) = match &scope {
            RoleScope::Global => ("global", None),
            RoleScope::Project { project_id } => ("project", Some(project_id.as_str())),
        };
        transaction
            .execute(
                UPSERT_ROLE,
                (role_id.as_str(), kind, project, name.as_str(), recorded_at()?),
            )
            .await?;
        let role = read_role(&transaction, &role_id)
            .await?
            .ok_or(GateError::UnknownRole)?;
        transaction.commit().await?;
        Ok(role)
    }

    async fn delete_role(&self, role_id: &str) -> Result<(), GateError> {
        check_mutable_role(role_id)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        if read_role(&transaction, role_id).await?.is_none() {
            return Err(GateError::UnknownRole);
        }
        let mut rows = transaction.query(ROLE_IN_USE, (role_id,)).await?;
        if rows.next().await?.is_some() {
            return Err(GateError::InUse);
        }
        drop(rows);
        transaction
            .execute(DELETE_ROLE_ASSIGNMENTS, (role_id,))
            .await?;
        transaction.execute(DELETE_ROLE, (role_id,)).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn change_assignment(
        &self,
        role_id: &str,
        provider: &str,
        name: &str,
        assign: bool,
    ) -> Result<(), GateError> {
        check_mutable_role(role_id)?;
        if provider.trim().is_empty() || name.trim().is_empty() {
            return Err(GateError::InvalidRoleInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if read_role(&connection, role_id).await?.is_none() {
            return Err(GateError::UnknownRole);
        }
        if assign {
            connection
                .execute(INSERT_ASSIGNMENT, (role_id, provider, name, recorded_at()?))
                .await?;
        } else {
            connection
                .execute(DELETE_ASSIGNMENT, (role_id, provider, name))
                .await?;
        }
        self.reevaluate_affected(&connection, AFFECTED_INSTANCES, role_id)
            .await?;
        Ok(())
    }

    async fn upsert_policy(
        &self,
        policy_id: String,
        scope: RoleScope,
        mode: CombinationMode,
        rules: Vec<QuorumRule>,
    ) -> Result<QuorumPolicy, GateError> {
        if policy_id.trim().is_empty()
            || rules.iter().any(|rule| rule.required_approvals == 0)
            || matches!(&scope, RoleScope::Project { project_id } if project_id.trim().is_empty())
        {
            return Err(GateError::InvalidPolicyInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut rows = transaction
            .query(LOAD_POLICY, (policy_id.as_str(),))
            .await?;
        let exists = rows.next().await?.is_some();
        drop(rows);
        if exists && load_policy(&transaction, &policy_id).await?.scope != scope {
            return Err(GateError::ScopeMismatch);
        }
        let (kind, project) = scope_parts(&scope);
        let now = recorded_at()?;
        let human_id = scope.human_role_id();
        for rule in &rules {
            if rule.role_id == human_id {
                transaction
                    .execute(
                        ENSURE_HUMAN_ROLE,
                        (human_id.as_str(), kind, project, HUMAN_ROLE_NAME, now),
                    )
                    .await?;
            } else {
                let role = read_role(&transaction, &rule.role_id)
                    .await?
                    .ok_or(GateError::UnknownRole)?;
                if role.scope != scope {
                    return Err(GateError::ScopeMismatch);
                }
            }
        }
        let mode_value = match mode {
            CombinationMode::And => "and",
            CombinationMode::Or => "or",
        };
        transaction
            .execute(UPSERT_POLICY, (policy_id.as_str(), kind, project, mode_value, now))
            .await?;
        transaction
            .execute(DELETE_POLICY_RULES, (policy_id.as_str(),))
            .await?;
        for (position, rule) in rules.iter().enumerate() {
            let position = i64::try_from(position).map_err(|_| GateError::InvalidPolicyInput)?;
            transaction
                .execute(
                    INSERT_POLICY_RULE,
                    (
                        policy_id.as_str(),
                        position,
                        rule.role_id.as_str(),
                        i64::from(rule.required_approvals),
                    ),
                )
                .await?;
        }
        let policy = load_policy(&transaction, &policy_id).await?;
        transaction.commit().await?;
        self.reevaluate_affected(&connection, AFFECTED_POLICY_INSTANCES, &policy_id)
            .await?;
        Ok(policy)
    }

    async fn delete_policy(&self, policy_id: &str) -> Result<(), GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let mut rows = transaction.query(LOAD_POLICY, (policy_id,)).await?;
        if rows.next().await?.is_none() {
            return Err(GateError::UnknownPolicy);
        }
        drop(rows);
        let mut rows = transaction.query(POLICY_IN_USE, (policy_id,)).await?;
        if rows.next().await?.is_some() {
            return Err(GateError::InUse);
        }
        drop(rows);
        transaction
            .execute(DELETE_POLICY_RULES, (policy_id,))
            .await?;
        transaction.execute(DELETE_POLICY, (policy_id,)).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn list_roles(&self, scope: &RoleScope) -> Result<Vec<GateRole>, GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut roles = vec![GateRole {
            id: scope.human_role_id(),
            scope: scope.clone(),
            name: HUMAN_ROLE_NAME.to_owned(),
            members: vec![GateIdentity::User],
            built_in: true,
        }];
        let ids = scoped_ids(&connection, LIST_ROLE_IDS, scope).await?;
        for id in ids {
            roles.push(
                read_role(&connection, &id)
                    .await?
                    .ok_or(GateError::UnknownRole)?,
            );
        }
        Ok(roles)
    }

    async fn list_policies(&self, scope: &RoleScope) -> Result<Vec<QuorumPolicy>, GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let ids = scoped_ids(&connection, LIST_POLICY_IDS, scope).await?;
        let mut policies = Vec::new();
        for id in ids {
            policies.push(load_policy(&connection, &id).await?);
        }
        Ok(policies)
    }

    async fn validate_selection(&self, project_id: &str, selection: &GatePolicySelection) -> Result<(), GateError> {
        if let GatePolicySelection::Quorum { policy_id, .. } = selection {
            let database = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&database).await?;
            let policy = load_policy(&connection, policy_id).await?;
            if matches!(&policy.scope, RoleScope::Project { project_id: owner } if owner != project_id) {
                return Err(GateError::ScopeMismatch);
            }
        }
        Ok(())
    }

    async fn read_progress(&self, ticket_id: &str, stage_number: u32) -> Result<Option<GateProgress>, GateError> {
        let stage = encode_stage(stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LOAD_INSTANCE, (ticket_id, stage)).await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        let project_id: String = row.get(0)?;
        let selection: GatePolicySelection = serde_json::from_str(&row.get::<String>(1)?)?;
        let run = read_run(&row)?;
        let StageRunBasis::Execution { execution_id, .. } = run;
        let completed = row.get::<i64>(4)? != 0;
        drop(rows);
        let mut votes = Vec::new();
        let execution = execution_id.to_string();
        let mut rows = connection
            .query(INSTANCE_VOTE_HISTORY, (ticket_id, stage, execution.as_str()))
            .await?;
        while let Some(row) = rows.next().await? {
            votes.push(read_vote(&row)?);
        }
        drop(rows);
        let (opening, _) = self.list_opening(ticket_id, stage_number).await?;
        let (evaluation, rules) = if let Some(opening) = &opening {
            let rules = match &opening.evidence {
                OpeningEvidence::Quorum { policy } => policy.rules.clone(),
                _ => Vec::new(),
            };
            (GateEvaluation::Open, rules)
        } else if let GatePolicySelection::Quorum { policy, .. } = &selection {
            let rules = if let Some(policy) = policy {
                let roles = load_roles(&connection, &policy.scope).await?;
                evaluate_policy(policy, &roles, &[]).evidence.rules
            } else {
                Vec::new()
            };
            let evidence = StageOutcomeEvidence {
                ticket_id: ticket_id.to_owned(),
                stage_number,
                run,
                flow_completed: completed,
            };
            let evaluation = Self::evaluate_on(&connection, project_id, selection.clone(), evidence).await?;
            (evaluation, rules)
        } else {
            (
                if completed {
                    GateEvaluation::WaitingForApproval
                } else {
                    GateEvaluation::WaitingForWork
                },
                Vec::new(),
            )
        };
        Ok(Some(GateProgress {
            selection,
            run,
            evaluation,
            rules,
            votes,
            opening,
        }))
    }

    async fn reevaluate_affected(&self, connection: &Connection, query: &str, id: &str) -> Result<(), GateError> {
        let mut rows = connection.query(query, (id,)).await?;
        let mut instances = Vec::new();
        while let Some(row) = rows.next().await? {
            instances.push((row.get::<String>(0)?, decode_stage(row.get(1)?)?));
        }
        drop(rows);
        for (ticket_id, stage) in instances {
            if let Some((execution_id, evaluation)) = self.reevaluate_instance(&ticket_id, stage).await? {
                let _ = self
                    .broadcasts
                    .send(GateBroadcast::EvaluationChanged {
                        ticket_id,
                        stage_number: stage,
                        execution_id,
                        evaluation,
                    })
                    .await;
            }
        }
        Ok(())
    }

    async fn record_vote(&self, vote: GateVote, approval: bool) -> Result<GateResponse, GateError> {
        let stage = encode_stage(vote.stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = vote.execution_id.to_string();
        let mut rows = connection
            .query(LOAD_INSTANCE, (vote.ticket_id.as_str(), stage))
            .await?;
        if let Some(row) = rows.next().await? {
            let selection: GatePolicySelection = serde_json::from_str(&row.get::<String>(1)?)?;
            if matches!(selection, GatePolicySelection::Quorum { .. }) {
                return if approval {
                    Ok(GateResponse::GateVoteRecorded { vote })
                } else {
                    Err(GateError::QuorumVoteRefused)
                };
            }
        }
        drop(rows);
        if let GateIdentity::Agent { provider, name } = &vote.identity {
            let mut rows = connection
                .query(AGENT_TARGET, (vote.ticket_id.as_str(), stage))
                .await?;
            let row = rows.next().await?.ok_or(GateError::AgentNotAuthorized)?;
            let stored: Option<String> = row.get(1)?;
            let flow: Option<String> = row.get(2)?;
            let status: String = row.get(3)?;
            let state: String = row.get(4)?;
            let current: i64 = row.get(5)?;
            let completed_flow: Option<String> = row.get(6)?;
            let completed_status: Option<String> = row.get(7)?;
            if stored.as_deref() != Some(execution.as_str())
                || status != "\"running\""
                || state != "\"active\""
                || current != stage
                || flow.is_none()
                || flow != completed_flow
                || !matches!(completed_status.as_deref(), Some("Succeeded" | "Failed" | "Aborted"))
            {
                return Err(GateError::AgentNotAuthorized);
            }
            drop(rows);
            let mut rows = connection
                .query(LOAD_INSTANCE, (vote.ticket_id.as_str(), stage))
                .await?;
            let row = rows.next().await?.ok_or(GateError::AgentNotAuthorized)?;
            let selection: GatePolicySelection = serde_json::from_str(&row.get::<String>(1)?)?;
            if row.get::<Option<String>>(3)?.as_deref() != Some(execution.as_str()) {
                return Err(GateError::AgentNotAuthorized);
            }
            let GatePolicySelection::Quorum { policy_id, .. } = selection else {
                return Err(GateError::AgentNotAuthorized);
            };
            drop(rows);
            let mut rows = connection
                .query(AGENT_ROLE, (policy_id.as_str(), provider.as_str(), name.as_str()))
                .await?;
            if rows.next().await?.is_none() {
                return Err(GateError::AgentNotAuthorized);
            }
        } else {
            let mut rows = connection
                .query(INSTANCE_EXECUTION_SQL, (vote.ticket_id.as_str(), stage))
                .await?;
            match rows.next().await? {
                Some(row) if row.get::<Option<String>>(0)?.as_deref() != Some(execution.as_str()) => {
                    if approval {
                        return Ok(GateResponse::GateVoteRecorded { vote });
                    }
                    return Err(GateError::BasisExecutionMismatch);
                }
                None if !approval => return Err(GateError::BasisExecutionMismatch),
                _ => (),
            }
        }
        if !approval {
            let mut rows = connection
                .query(IS_OPEN, (vote.ticket_id.as_str(), stage))
                .await?;
            if rows.next().await?.is_some() {
                return Err(GateError::GateAlreadyOpen);
            }
        }
        let vote = insert_vote(&connection, vote).await?;
        let _ = self
            .broadcasts
            .send(GateBroadcast::VoteRecorded {
                ticket_id: vote.ticket_id.clone(),
                stage_number: vote.stage_number,
                vote: vote.clone(),
            })
            .await;
        self.reevaluate_instance(&vote.ticket_id, vote.stage_number)
            .await?;
        Ok(GateResponse::GateVoteRecorded { vote })
    }

    async fn list_opening(
        &self,
        ticket_id: &str,
        stage_number: u32,
    ) -> Result<(Option<GateOpening>, Vec<GateVote>), GateError> {
        let stage = encode_stage(stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LOAD_OPENING, (ticket_id, stage)).await?;
        let Some(row) = rows.next().await? else {
            return Ok((None, Vec::new()));
        };
        let basis = match row.get::<String>(0)?.as_str() {
            "quorum" => OpeningBasis::Quorum,
            "override" => OpeningBasis::Override,
            "user_open" => OpeningBasis::UserOpen,
            "historical" => OpeningBasis::Historical,
            _ => return Err(GateError::StoredDecisionInvalid),
        };
        let execution_id = if matches!(basis, OpeningBasis::Quorum | OpeningBasis::UserOpen) {
            row.get::<Option<String>>(3)?
                .map(|value| {
                    Uuid::parse_str(&value)
                        .map(FlowExecutionId)
                        .map_err(|_| GateError::StoredDecisionInvalid)
                })
                .transpose()?
        } else {
            None
        };
        let evidence: OpeningEvidence = serde_json::from_str(&row.get::<String>(2)?)?;
        let opening = GateOpening {
            ticket_id: ticket_id.to_owned(),
            stage_number,
            basis,
            opened_at: row.get(1)?,
            execution_id,
            evidence,
        };
        drop(rows);
        let mut votes = Vec::new();
        if let OpeningEvidence::Quorum { policy } = &opening.evidence {
            let ids: BTreeSet<_> = policy
                .rules
                .iter()
                .flat_map(|rule| rule.counted_vote_ids.iter())
                .collect();
            for id in ids {
                let mut rows = connection
                    .query(LOAD_COUNTED_VOTE, (id.as_str(), ticket_id, stage))
                    .await?;
                let row = rows.next().await?.ok_or(GateError::StoredDecisionInvalid)?;
                votes.push(read_vote(&row)?);
            }
        }
        Ok((Some(opening), votes))
    }

    async fn record_decision(
        &self,
        ticket_id: String,
        stage_number: u32,
        kind: DecisionKind,
        signer: DecisionSigner,
        basis: Option<ApprovalBasis>,
    ) -> Result<GateDecision, GateError> {
        let stage = encode_stage(stage_number)?;
        let recorded_at = recorded_at()?;
        let id = decision_id();
        let (basis_ticket, basis_stage, basis_execution) = match &basis {
            Some(basis) => (
                Some(basis.ticket_id.as_str()),
                Some(encode_stage(basis.stage_number)?),
                Some(basis.execution_id.to_string()),
            ),
            None => (None, None, None),
        };
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(
                INSERT_DECISION_SQL,
                (
                    id.as_str(),
                    ticket_id.as_str(),
                    stage,
                    kind.as_str(),
                    signer.as_str(),
                    basis_ticket,
                    basis_stage,
                    basis_execution,
                    recorded_at,
                ),
            )
            .await?;
        let decision = GateDecision {
            id,
            ticket_id: ticket_id.clone(),
            stage_number,
            kind,
            signer,
            basis,
            recorded_at,
        };
        if kind == DecisionKind::Override {
            let evidence = serde_json::to_string(&OpeningEvidence::Override {
                decision_id: decision.id.clone(),
            })?;
            transaction
                .execute(
                    INSERT_OVERRIDE_OPENING_SQL,
                    (ticket_id.as_str(), stage, recorded_at, evidence),
                )
                .await?;
        }
        transaction.commit().await?;
        let _ = self
            .broadcasts
            .send(GateBroadcast::DecisionRecorded {
                ticket_id: ticket_id.clone(),
                stage_number,
                decision: decision.clone(),
            })
            .await;
        Ok(decision)
    }

    async fn evaluate(
        &self,
        project_id: String,
        selection: GatePolicySelection,
        evidence: StageOutcomeEvidence,
    ) -> Result<GateEvaluation, GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        Self::evaluate_on(&connection, project_id, selection, evidence).await
    }

    async fn evaluate_on(
        connection: &Connection,
        project_id: String,
        selection: GatePolicySelection,
        evidence: StageOutcomeEvidence,
    ) -> Result<GateEvaluation, GateError> {
        let stage = encode_stage(evidence.stage_number)?;
        let selection_json = serde_json::to_string(&selection)?;
        let StageRunBasis::Execution { flow_id, execution_id } = evidence.run;
        let (flow, execution) = (flow_id.to_string(), execution_id.to_string());
        let work_completed = evidence.flow_completed;
        connection
            .execute(
                UPSERT_INSTANCE,
                (
                    evidence.ticket_id.as_str(),
                    stage,
                    project_id.as_str(),
                    selection_json,
                    flow.as_str(),
                    execution.as_str(),
                    i64::from(work_completed),
                    recorded_at()?,
                ),
            )
            .await?;
        let mut rows = connection
            .query(IS_OPEN, (evidence.ticket_id.as_str(), stage))
            .await?;
        let evaluation = if rows.next().await?.is_some() {
            GateEvaluation::Open
        } else if !work_completed {
            GateEvaluation::WaitingForWork
        } else {
            match selection {
                GatePolicySelection::UserOpen => user_open(connection, &evidence, stage, &execution).await?,
                GatePolicySelection::Quorum { policy, .. } => {
                    if matches!(policy.as_ref().map(|p| &p.scope), Some(RoleScope::Project { project_id: owner }) if owner != &project_id)
                    {
                        return Err(GateError::ScopeMismatch);
                    }
                    let mut binding = connection
                        .query(
                            READ_DEBATE_BINDING,
                            (evidence.ticket_id.as_str(), stage, execution.as_str()),
                        )
                        .await?;
                    if let Some(row) = binding.next().await? {
                        let binding = decode(&row)?;
                        if binding.view.state == DebateBindingState::Blocked
                            || binding
                                .view
                                .outcome_kind
                                .is_some_and(|value| value != DebateOutcomeKind::Consensus)
                        {
                            GateEvaluation::Blocked
                        } else if let Some(policy) = policy {
                            let roster = binding.view.roster;
                            let roles: Vec<RoleMembership> = roster
                                .roles
                                .iter()
                                .map(|role| RoleMembership {
                                    role_id: role.role_id.clone(),
                                    scope: role.scope.clone(),
                                    members: roster
                                        .members
                                        .iter()
                                        .filter(|member| member.role_ids.contains(&role.role_id))
                                        .map(|member| member.identity.clone())
                                        .collect(),
                                })
                                .collect();
                            if evaluate_policy(&policy, &roles, &[]).outcome == PolicyOutcome::Impossible {
                                GateEvaluation::Blocked
                            } else {
                                GateEvaluation::WaitingForApproval
                            }
                        } else {
                            GateEvaluation::WaitingForApproval
                        }
                    } else {
                        GateEvaluation::WaitingForApproval
                    }
                }
            }
        };
        Ok(evaluation)
    }

    pub(super) async fn reevaluate_instance(
        &self,
        ticket_id: &str,
        stage_number: u32,
    ) -> Result<Option<(FlowExecutionId, GateEvaluation)>, GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = transaction
            .query(LOAD_ACTIVE_INSTANCE, (ticket_id, encode_stage(stage_number)?))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        let project_id = row.get(0)?;
        let selection = serde_json::from_str(&row.get::<String>(1)?)?;
        let run = read_run(&row)?;
        let flow_completed = row.get::<i64>(4)? != 0;
        drop(rows);
        let evidence = StageOutcomeEvidence {
            ticket_id: ticket_id.to_owned(),
            stage_number,
            run,
            flow_completed,
        };
        let evaluation = Self::evaluate_on(&transaction, project_id, selection, evidence).await?;
        transaction.commit().await?;
        let StageRunBasis::Execution { execution_id, .. } = run;
        Ok(Some((execution_id, evaluation)))
    }

    async fn list_decisions(&self, ticket_id: &str, stage_number: u32) -> Result<Vec<GateDecision>, GateError> {
        let stage = encode_stage(stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_DECISIONS_SQL, (ticket_id, stage))
            .await?;
        let mut decisions = Vec::new();
        while let Some(row) = rows.next().await? {
            decisions.push(GateDecision {
                id: row.get(0)?,
                ticket_id: row.get(1)?,
                stage_number: decode_stage(row.get(2)?)?,
                kind: DecisionKind::parse(&row.get::<String>(3)?)?,
                signer: DecisionSigner::parse(&row.get::<String>(4)?)?,
                basis: read_basis(row.get(5)?, row.get(6)?, row.get(7)?)?,
                recorded_at: row.get(8)?,
            });
        }
        Ok(decisions)
    }
}

fn read_run(row: &Row) -> Result<StageRunBasis, GateError> {
    match (row.get::<Option<String>>(2)?, row.get::<Option<String>>(3)?) {
        (Some(flow), Some(execution)) => Ok(StageRunBasis::Execution {
            flow_id: FlowId(Uuid::parse_str(&flow).map_err(|_| GateError::StoredDecisionInvalid)?),
            execution_id: FlowExecutionId(Uuid::parse_str(&execution).map_err(|_| GateError::StoredDecisionInvalid)?),
        }),
        _ => Err(GateError::StoredDecisionInvalid),
    }
}

fn scope_parts(scope: &RoleScope) -> (&str, Option<&str>) {
    match scope {
        RoleScope::Global => ("global", None),
        RoleScope::Project { project_id } => ("project", Some(project_id.as_str())),
    }
}

async fn scoped_ids(connection: &Connection, query: &str, scope: &RoleScope) -> Result<Vec<String>, GateError> {
    let (kind, project) = scope_parts(scope);
    let mut rows = connection.query(query, (kind, project)).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(row.get(0)?);
    }
    Ok(ids)
}

fn check_mutable_role(role_id: &str) -> Result<(), GateError> {
    if role_id.starts_with("human:") {
        return Err(GateError::BuiltInRole);
    }
    Ok(())
}

async fn read_role(connection: &Connection, role_id: &str) -> Result<Option<GateRole>, GateError> {
    let mut rows = connection.query(READ_ROLE, (role_id,)).await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    let scope = match (row.get::<String>(0)?.as_str(), row.get::<Option<String>>(1)?) {
        ("global", None) => RoleScope::Global,
        ("project", Some(project_id)) => RoleScope::Project { project_id },
        _ => return Err(GateError::StoredDecisionInvalid),
    };
    let name = row.get(2)?;
    drop(rows);
    let mut rows = connection.query(ROLE_MEMBER_LIST, (role_id,)).await?;
    let mut members = Vec::new();
    while let Some(row) = rows.next().await? {
        members.push(GateIdentity::Agent {
            provider: row.get(0)?,
            name: row.get(1)?,
        });
    }
    Ok(Some(GateRole {
        id: role_id.to_owned(),
        scope,
        name,
        members,
        built_in: role_id.starts_with("human:"),
    }))
}

async fn insert_vote(connection: &Connection, vote: GateVote) -> Result<GateVote, GateError> {
    let (kind, provider, name) = match &vote.identity {
        GateIdentity::User => ("user", None, None),
        GateIdentity::Agent { provider, name } => ("agent", Some(provider.as_str()), Some(name.as_str())),
    };
    let decision = match vote.decision {
        VoteDecision::Yes => "yes",
        VoteDecision::No => "no",
    };
    connection
        .execute(
            INSERT_VOTE,
            (
                vote.vote_id.as_str(),
                vote.ticket_id.as_str(),
                encode_stage(vote.stage_number)?,
                vote.execution_id.to_string(),
                kind,
                provider,
                name,
                decision,
                vote.reason.as_deref(),
                vote.discuss_session_id.as_deref(),
                vote.node_execution_id.as_deref(),
                vote.request_correlation.as_deref(),
                vote.recorded_at,
            ),
        )
        .await?;
    Ok(vote)
}

fn read_vote(row: &Row) -> Result<GateVote, GateError> {
    let identity = match (
        row.get::<String>(4)?.as_str(),
        row.get::<Option<String>>(5)?,
        row.get::<Option<String>>(6)?,
    ) {
        ("user", None, None) => GateIdentity::User,
        ("agent", Some(provider), Some(name)) => GateIdentity::Agent { provider, name },
        _ => return Err(GateError::StoredDecisionInvalid),
    };
    let decision = match row.get::<String>(7)?.as_str() {
        "yes" => VoteDecision::Yes,
        "no" => VoteDecision::No,
        _ => return Err(GateError::StoredDecisionInvalid),
    };
    Ok(GateVote {
        vote_id: row.get(0)?,
        ticket_id: row.get(1)?,
        stage_number: decode_stage(row.get(2)?)?,
        execution_id: FlowExecutionId(
            Uuid::parse_str(&row.get::<String>(3)?).map_err(|_| GateError::StoredDecisionInvalid)?,
        ),
        identity,
        decision,
        reason: row.get(8)?,
        discuss_session_id: row.get(9)?,
        node_execution_id: row.get(10)?,
        request_correlation: row.get(11)?,
        recorded_at: row.get(12)?,
    })
}

pub(super) async fn persist_opening(
    connection: &Connection,
    ticket_id: &str,
    stage: i64,
    basis: &str,
    evidence: OpeningEvidence,
) -> Result<(), GateError> {
    connection
        .execute(
            INSERT_OPENING,
            (
                ticket_id,
                stage,
                basis,
                recorded_at()?,
                serde_json::to_string(&evidence)?,
            ),
        )
        .await?;
    Ok(())
}

async fn user_open(
    connection: &Connection,
    evidence: &StageOutcomeEvidence,
    stage: i64,
    execution: &str,
) -> Result<GateEvaluation, GateError> {
    let mut rows = connection
        .query(USER_OPEN_DECISION, (evidence.ticket_id.as_str(), stage, execution))
        .await?;
    let decision_id = if let Some(row) = rows.next().await? {
        Some(row.get::<String>(0)?)
    } else {
        let mut votes = connection
            .query(LATEST_USER_VOTE, (evidence.ticket_id.as_str(), stage, execution))
            .await?;
        match votes.next().await? {
            Some(row) if row.get::<String>(1)? == "yes" => Some(row.get::<String>(0)?),
            _ => None,
        }
    };
    if let Some(decision_id) = decision_id {
        persist_opening(
            connection,
            &evidence.ticket_id,
            stage,
            "user_open",
            OpeningEvidence::UserOpen { decision_id },
        )
        .await?;
        Ok(GateEvaluation::Open)
    } else {
        Ok(GateEvaluation::WaitingForApproval)
    }
}

pub(super) async fn load_policy(connection: &Connection, policy_id: &str) -> Result<QuorumPolicy, GateError> {
    let mut rows = connection.query(LOAD_POLICY, (policy_id,)).await?;
    let row = rows.next().await?.ok_or(GateError::UnknownPolicy)?;
    let scope = match (row.get::<String>(0)?.as_str(), row.get::<Option<String>>(1)?) {
        ("global", None) => RoleScope::Global,
        ("project", Some(project_id)) => RoleScope::Project { project_id },
        _ => return Err(GateError::StoredDecisionInvalid),
    };
    let mode = match row.get::<String>(2)?.as_str() {
        "and" => CombinationMode::And,
        "or" => CombinationMode::Or,
        _ => return Err(GateError::StoredDecisionInvalid),
    };
    let revision = u64::try_from(row.get::<i64>(3)?).map_err(|_| GateError::StoredDecisionInvalid)?;
    let mut rows = connection.query(LOAD_POLICY_RULES, (policy_id,)).await?;
    let mut rules = Vec::new();
    while let Some(row) = rows.next().await? {
        rules.push(QuorumRule {
            role_id: row.get(0)?,
            required_approvals: u32::try_from(row.get::<i64>(1)?).map_err(|_| GateError::StoredDecisionInvalid)?,
        });
    }
    Ok(QuorumPolicy {
        id: policy_id.to_owned(),
        scope,
        mode,
        revision,
        rules,
    })
}

async fn load_roles(connection: &Connection, scope: &RoleScope) -> Result<Vec<RoleMembership>, GateError> {
    let (kind, project) = match scope {
        RoleScope::Global => ("global", None),
        RoleScope::Project { project_id } => ("project", Some(project_id.as_str())),
    };
    let mut rows = connection.query(LOAD_ROLES, (kind, project)).await?;
    let mut roles: Vec<RoleMembership> = Vec::new();
    while let Some(row) = rows.next().await? {
        let role_id: String = row.get(0)?;
        if roles.last().is_none_or(|role| role.role_id != role_id) {
            roles.push(RoleMembership {
                role_id,
                scope: scope.clone(),
                members: BTreeSet::new(),
            });
        }
        match (row.get::<Option<String>>(1)?, row.get::<Option<String>>(2)?) {
            (Some(provider), Some(name)) => {
                if let Some(role) = roles.last_mut() {
                    role.members.insert(GateIdentity::Agent { provider, name });
                }
            }
            (None, None) => (),
            _ => return Err(GateError::StoredDecisionInvalid),
        }
    }
    Ok(roles)
}

impl DecisionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Decline => "decline",
            Self::Override => "override",
        }
    }
    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "approval" => Ok(Self::Approval),
            "decline" => Ok(Self::Decline),
            "override" => Ok(Self::Override),
            _ => Err(GateError::StoredDecisionInvalid),
        }
    }
}

impl DecisionSigner {
    fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
        }
    }
    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "user" => Ok(Self::User),
            "agent" => Ok(Self::Agent),
            _ => Err(GateError::StoredSignerInvalid),
        }
    }
}

fn read_basis(
    ticket_id: Option<String>,
    stage_number: Option<i64>,
    execution_id: Option<String>,
) -> Result<Option<ApprovalBasis>, GateError> {
    match (ticket_id, stage_number, execution_id) {
        (Some(ticket_id), Some(stage_number), Some(execution_id)) => Ok(Some(ApprovalBasis {
            ticket_id,
            stage_number: decode_stage(stage_number)?,
            execution_id: FlowExecutionId(
                Uuid::parse_str(&execution_id).map_err(|_| GateError::StoredDecisionInvalid)?,
            ),
        })),
        (None, None, None) => Ok(None),
        _ => Err(GateError::BasisMismatch),
    }
}

/// Drives Gate requests while its generated bus handler remains open.
pub(super) async fn run_actor(mut actor: Actor) {
    while let Some(request) = actor.requests.recv().await {
        let result = actor.handle_message(request.payload).await;
        let _ = request.reply_to.send(result);
    }
}

#[cfg(test)]
mod tests;
