//! Validate Context prerequisites before attempting delivery.
use super::actor::Actor;
use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::context_materialize::{ensure_context_skill, ensure_context_team};
use super::types::{
    ContextPayload, LinkRow, LinkedContextSkill, LinkedContextTeam, RoomPayload, WorkRevision, WorkshopError,
};
use crate::project::knowledge_summary::read_knowledge_summary;
use crate::utils::database::open_local_db;
use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use std::path::Path;

const CONTEXT_LINKS: &str = include_str!("queries/context_links.sql");

// --- context delivery (subtask 11) ---
pub(super) struct ContextApplier;
#[async_trait]
impl RoomApplier for ContextApplier {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        link: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        let RoomPayload::Context(payload) = &revision.payload else {
            return Err(ApplyFailure::InvalidContext);
        };
        let summary = read_knowledge_summary(ctx.bus_context)
            .await
            .map_err(|_| ApplyFailure::KnowledgeUnavailable)?;
        let ids: Vec<_> = summary
            .documents
            .into_iter()
            .map(|document| document.backend_id)
            .collect();
        validate_knowledge(payload, &ids, summary.possibly_truncated)?;
        let skill_id = ensure_context_skill(ctx.bus_context, &link.work_item_id, revision.revision, payload).await?;
        Ok(context_target(skill_id))
    }
}

// --- context delivery (subtask 11) ---
#[async_trait]
trait ContextTeams: Sync {
    async fn ensure(&self, project: &str, leader: &str, skills: &[String]) -> Result<String, WorkshopError>;
}

struct BusTeams<'a>(&'a BusRpcContext);

#[async_trait]
impl ContextTeams for BusTeams<'_> {
    async fn ensure(&self, project: &str, leader: &str, skills: &[String]) -> Result<String, WorkshopError> {
        ensure_context_team(self.0, project, leader, skills).await
    }
}

fn context_target(skill_id: String) -> AppliedTarget {
    AppliedTarget::Context { skill_id }
}

async fn linked_skills(config_dir: &Path, project: &str) -> Result<Vec<LinkedContextSkill>, WorkshopError> {
    let db = open_local_db(config_dir).await?;
    let conn = connect_database(&db).await?;
    let mut rows = conn.query(CONTEXT_LINKS, (project,)).await?;
    let mut skills = Vec::new();
    while let Some(row) = rows.next().await? {
        let revision: Option<i64> = row.get(2)?;
        let Some(revision) = revision else {
            continue;
        };
        let target: String = row.get(3)?;
        let AppliedTarget::Context { skill_id } = serde_json::from_str(&target)? else {
            return Err(WorkshopError::InvalidInput);
        };
        skills.push(LinkedContextSkill {
            work_item_id: row.get(1)?,
            revision,
            skill_id,
        });
    }
    Ok(skills)
}

// --- context delivery (subtask 11) ---
impl Actor {
    pub(super) async fn get_linked_context_team(
        &self,
        project: &str,
        base: &str,
    ) -> Result<Option<LinkedContextTeam>, WorkshopError> {
        let skills = linked_skills(&self.config_dir, project).await?;
        compose_team(&BusTeams(&self.bus_context), project, base, skills).await
    }
}

async fn compose_team(
    runtime: &dyn ContextTeams,
    project: &str,
    base: &str,
    skills: Vec<LinkedContextSkill>,
) -> Result<Option<LinkedContextTeam>, WorkshopError> {
    if skills.is_empty() {
        return Ok(None);
    }
    let ids = skills
        .iter()
        .map(|skill| skill.skill_id.clone())
        .collect::<Vec<_>>();
    let leader_id = runtime.ensure(project, base, &ids).await?;
    Ok(Some(LinkedContextTeam { leader_id, skills }))
}

fn validate_knowledge(payload: &ContextPayload, ids: &[String], truncated: bool) -> Result<(), ApplyFailure> {
    if payload.knowledge_ids.iter().any(|id| !ids.contains(id)) {
        return Err(if truncated {
            ApplyFailure::KnowledgeUnavailable
        } else {
            ApplyFailure::UnknownKnowledge
        });
    }
    Ok(())
}

// --- context delivery (subtask 11) ---
#[cfg(test)]
mod tests {
    use super::{
        ApplyFailure, ContextPayload, ContextTeams, LinkedContextSkill, WorkshopError, compose_team, context_target,
        linked_skills, validate_knowledge,
    };
    use crate::utils::error::YachError;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::types::ContextCompositionError;
    use async_trait::async_trait;
    use aves::utils::database::connect_database;
    use std::error::Error;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeTeams {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    #[async_trait]
    impl ContextTeams for FakeTeams {
        async fn ensure(&self, _: &str, leader: &str, skills: &[String]) -> Result<String, WorkshopError> {
            self.calls
                .lock()
                .unwrap()
                .push((leader.to_owned(), skills.to_vec()));
            Ok(leader.to_owned())
        }
    }

    struct FailingTeams;

    #[async_trait]
    impl ContextTeams for FailingTeams {
        async fn ensure(&self, _: &str, _: &str, _: &[String]) -> Result<String, WorkshopError> {
            Err(WorkshopError::ContextUnavailable(ContextCompositionError::Dispatch(
                Box::new(YachError::Discuss(corv::DiscussError::UnknownCustomAsset)),
            )))
        }
    }

    fn skill(id: &str) -> LinkedContextSkill {
        LinkedContextSkill {
            work_item_id: id.into(),
            revision: 1,
            skill_id: id.into(),
        }
    }

    #[tokio::test]
    async fn launch_composes_and_replaces_current_skills() {
        let runtime = FakeTeams::default();
        let team = compose_team(
            &runtime,
            "project",
            "new-leader",
            vec![skill("linked"), skill("copied")],
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(team.leader_id, "new-leader");
        assert_eq!(team.skills, vec![skill("linked"), skill("copied")]);
        compose_team(&runtime, "project", "new-leader", vec![skill("copied")])
            .await
            .unwrap();
        let calls = runtime.calls.lock().unwrap();
        assert_eq!(calls[0].1, vec!["linked", "copied"]);
        assert_eq!(calls[1].1, vec!["copied"]);
    }

    #[tokio::test]
    async fn no_skills_does_not_call_team_store() {
        let runtime = FakeTeams::default();
        assert!(
            compose_team(&runtime, "project", "leader", vec![])
                .await
                .unwrap()
                .is_none()
        );
        assert!(runtime.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn team_store_failure_preserves_source() {
        let error = compose_team(&FailingTeams, "project", "leader", vec![skill("linked")])
            .await
            .unwrap_err();
        assert_eq!(error.rpc_code(), "context_unavailable");
        assert!(matches!(error, WorkshopError::ContextUnavailable(_)));
        let source = error.source().unwrap().source().unwrap();
        assert!(matches!(
            source.downcast_ref::<YachError>(),
            Some(YachError::Discuss(corv::DiscussError::UnknownCustomAsset))
        ));
    }

    #[tokio::test]
    async fn current_links_include_copies_and_exclude_unlinked_or_unapplied() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        for (id, mode, revision, target) in [
            (
                "linked",
                "linked",
                Some(1_i64),
                Some("{\"room\":\"context\",\"skill_id\":\"linked\"}"),
            ),
            (
                "copied",
                "copied",
                Some(1_i64),
                Some("{\"room\":\"context\",\"skill_id\":\"copied\"}"),
            ),
            ("pending", "linked", None, None),
        ] {
            conn.execute(
                "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, 'context', 1, 1)",
                (id,),
            )
            .await
            .unwrap();
            conn.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, target_json, created_at, updated_at) VALUES (?1, ?1, 'project', ?2, ?3, ?4, 1, 1)", (id, mode, revision, target)).await.unwrap();
        }
        let runtime = FakeTeams::default();
        let skills = linked_skills(dir.path(), "project").await.unwrap();
        let team = compose_team(&runtime, "project", "new-leader", skills)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(team.skills, vec![skill("copied"), skill("linked")]);
        conn.execute("UPDATE workshop_links SET detached = 1 WHERE id = 'linked'", ())
            .await
            .unwrap();
        let skills = linked_skills(dir.path(), "project").await.unwrap();
        compose_team(&runtime, "project", "new-leader", skills)
            .await
            .unwrap();
        assert_eq!(runtime.calls.lock().unwrap()[1].1, vec!["copied"]);
        conn.execute("UPDATE workshop_links SET detached = 1 WHERE id = 'copied'", ())
            .await
            .unwrap();
        let skills = linked_skills(dir.path(), "project").await.unwrap();
        assert!(
            compose_team(&runtime, "project", "new-leader", skills)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(runtime.calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn unknown_and_truncated_knowledge_fail_closed() {
        let payload = ContextPayload {
            payload_version: 1,
            instructions: String::new(),
            guidance: vec![],
            knowledge_ids: vec!["unknown".into()],
        };
        assert!(matches!(
            validate_knowledge(&payload, &[], false),
            Err(ApplyFailure::UnknownKnowledge)
        ));
        assert!(matches!(
            validate_knowledge(&payload, &[], true),
            Err(ApplyFailure::KnowledgeUnavailable)
        ));
        assert!(matches!(
            validate_knowledge(&payload, &["unknown".into()], false),
            Ok(())
        ));
    }

    #[test]
    fn target_contains_only_skill_id() {
        assert_eq!(
            serde_json::to_value(context_target("skill".into())).unwrap(),
            serde_json::json!({"room": "context", "skill_id": "skill"})
        );
    }
}
