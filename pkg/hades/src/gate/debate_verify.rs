use std::collections::BTreeSet;

use aves::flow::{FlowExecutionId, NodeExecutionId};
use aves::utils::database::connect_database;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::actor::{Actor, persist_opening};
use super::debate::{
    DebateBackerRecord, DebateBindingState, DebateChildCorrelation, DebateOutcomeKind, DebateOutcomeRecord,
    DebateParticipantBinding, INSTANCE, decode,
};
use super::messages::GateBroadcast;
use super::policy::{GateIdentity, GatePolicySelection, PolicyOutcome, PolicyVote, RoleMembership, evaluate_policy};
use super::types::{DebateRoomEvidence, FrozenRoster, GateError, GateEvaluation, OpeningEvidence, encode_stage};

const BINDING: &str = include_str!("queries/read_debate_binding.sql");
const ROOM: &str = include_str!("queries/read_debate_binding_by_room.sql");
const IS_OPEN: &str = include_str!("queries/is_open.sql");

impl Actor {
    pub(super) async fn read_debate_binding_for_room(
        &self,
        room_id: &str,
    ) -> Result<Option<DebateRoomEvidence>, GateError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(ROOM, (room_id,)).await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let binding = decode(&row)?;
        let state = binding.view.state;
        Ok(Some(DebateRoomEvidence {
            evidence_stored: state == DebateBindingState::Terminal
                && binding.view.outcome_kind.is_some()
                && binding.outcome.is_some(),
            state,
        }))
    }

    pub(super) async fn verify_debate(
        &self,
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
    ) -> Result<GateEvaluation, GateError> {
        let stage = encode_stage(stage_number)?;
        let execution = execution_id.to_string();
        let db = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&db).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx.query(INSTANCE, (ticket_id.as_str(), stage)).await?;
        let Some(instance) = rows.next().await? else {
            return Ok(GateEvaluation::WaitingForApproval);
        };
        let actual: Option<String> = instance.get(3)?;
        let selection: GatePolicySelection = serde_json::from_str(&instance.get::<String>(1)?)?;
        let completed = instance.get::<i64>(4)? != 0;
        drop(rows);
        if actual.as_deref() != Some(execution.as_str()) || !matches!(selection, GatePolicySelection::Quorum { .. }) {
            return Ok(GateEvaluation::WaitingForApproval);
        }
        let mut rows = tx.query(IS_OPEN, (ticket_id.as_str(), stage)).await?;
        let already_open = rows.next().await?.is_some();
        drop(rows);
        if already_open {
            return Ok(GateEvaluation::Open);
        }
        if !completed {
            return Ok(GateEvaluation::WaitingForWork);
        }

        let mut rows = tx
            .query(BINDING, (ticket_id.as_str(), stage, execution.as_str()))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(GateEvaluation::WaitingForApproval);
        };
        let binding = decode(&row)?;
        drop(rows);

        if binding.view.state != DebateBindingState::Terminal
            || binding.view.outcome_kind != Some(DebateOutcomeKind::Consensus)
        {
            let evaluation = if binding.view.state == DebateBindingState::Blocked || binding.view.outcome_kind.is_some()
            {
                GateEvaluation::Blocked
            } else {
                GateEvaluation::WaitingForApproval
            };
            drop(tx);
            if evaluation == GateEvaluation::Blocked {
                let _ = self
                    .broadcasts
                    .send(GateBroadcast::EvaluationChanged {
                        ticket_id,
                        stage_number,
                        execution_id,
                        evaluation,
                    })
                    .await;
            }
            return Ok(evaluation);
        }
        let GatePolicySelection::Quorum {
            policy: Some(policy), ..
        } = binding.definition
        else {
            return Ok(GateEvaluation::WaitingForApproval);
        };
        if !matches!(selection, GatePolicySelection::Quorum { policy: Some(ref current), .. } if current == &policy) {
            return Ok(GateEvaluation::WaitingForApproval);
        }
        let (Some(room_id), Some(outcome), Some(child_flow), Some(child_node)) = (
            binding.view.room_id,
            binding.outcome,
            binding.child_flow,
            binding.child_node,
        ) else {
            return Ok(GateEvaluation::WaitingForApproval);
        };
        if !binding.participants_present {
            return Ok(GateEvaluation::WaitingForApproval);
        }
        let participants = binding.view.participants;
        let roster = binding.view.roster;
        let parse_id = |s: &str| Uuid::parse_str(s).map_err(|_| GateError::StoredDecisionInvalid);
        let correlation = DebateChildCorrelation {
            flow_id: binding.view.flow_id,
            flow_execution_id: FlowExecutionId(parse_id(&child_flow)?),
            node_execution_id: NodeExecutionId(parse_id(&child_node)?),
            node_id: binding.view.node_id,
        };
        let DebateOutcomeRecord::Consensus {
            proposal_id,
            answer,
            backers,
        } = serde_json::from_str(&outcome)?
        else {
            return Ok(GateEvaluation::Blocked);
        };
        let Some(votes) = backer_votes(&roster, &participants, &backers) else {
            return Ok(GateEvaluation::Blocked);
        };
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
        if evaluate_policy(&policy, &roles, &votes).outcome != PolicyOutcome::Passed {
            return Ok(GateEvaluation::Blocked);
        }
        persist_opening(
            &tx,
            &ticket_id,
            stage,
            "quorum",
            OpeningEvidence::Debate {
                policy,
                roster,
                participants,
                correlation,
                room_id,
                proposal_id,
                answer,
                backers,
            },
        )
        .await?;
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(GateBroadcast::EvaluationChanged {
                ticket_id,
                stage_number,
                execution_id,
                evaluation: GateEvaluation::Open,
            })
            .await;
        Ok(GateEvaluation::Open)
    }
}

fn backer_votes(
    roster: &FrozenRoster,
    participants: &[DebateParticipantBinding],
    backers: &[DebateBackerRecord],
) -> Option<Vec<PolicyVote>> {
    let mut identities = BTreeSet::new();
    let mut votes = Vec::new();
    for backer in backers {
        let identity = match backer {
            DebateBackerRecord::User => GateIdentity::User,
            DebateBackerRecord::Participant { participant_id } => {
                let mut matches = participants
                    .iter()
                    .filter(|p| &p.participant_id == participant_id);
                let participant = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                let mut members = roster
                    .members
                    .iter()
                    .filter(|m| m.label == participant.label);
                let member = members.next()?;
                if members.next().is_some()
                    || participant
                        .roles
                        .iter()
                        .any(|role| !member.role_ids.contains(role))
                {
                    return None;
                }
                member.identity.clone()
            }
        };
        if !roster.members.iter().any(|m| m.identity == identity) || !identities.insert(identity.clone()) {
            return None;
        }
        votes.push(PolicyVote {
            id: identity.member_key(),
            seq: 0,
            identity,
            yes: true,
        });
    }
    Some(votes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::types::FrozenMember;

    #[test]
    fn backers_must_map_to_distinct_frozen_identities() {
        let identity = GateIdentity::Agent {
            provider: "provider".into(),
            name: "reviewer".into(),
        };
        let roster = FrozenRoster {
            members: vec![FrozenMember {
                identity: identity.clone(),
                role_ids: vec!["reviewer".into()],
                label: "one".into(),
            }],
            roles: vec![],
        };
        let participants = vec![DebateParticipantBinding {
            label: "one".into(),
            participant_id: "p1".into(),
            roles: vec!["reviewer".into()],
        }];
        let backer = DebateBackerRecord::Participant {
            participant_id: "p1".into(),
        };
        assert_eq!(
            backer_votes(&roster, &participants, &[backer.clone()]).unwrap()[0].identity,
            identity
        );
        assert!(backer_votes(&roster, &participants, &[backer.clone(), backer]).is_none());
        assert!(
            backer_votes(
                &roster,
                &[],
                &[DebateBackerRecord::Participant {
                    participant_id: "p1".into()
                }]
            )
            .is_none()
        );
    }
}
