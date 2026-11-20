//! Materialize immutable Context revisions through Discuss.

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use corv::{DiscussError, GetCustomAgentOutput, GetCustomSkillOutput, SuccessOutput};
use serde::Deserialize;
use serde_json::{Value, json};

use super::apply::ApplyFailure;
use super::types::{ContextCompositionError, ContextPayload, WorkshopError};
use crate::application_ui::labels::workshop as labels;
use crate::backend::discuss_context_operation;
use crate::utils::error::YachError;

// --- context delivery (subtask 11) ---
#[async_trait]
trait SkillStore: Sync {
    async fn exists(&self, id: &str) -> Result<bool, ApplyFailure>;
    async fn create(&self, id: &str, contents: String) -> Result<(), ApplyFailure>;
}

struct DiscussSkills<'a>(&'a BusRpcContext);

#[async_trait]
impl SkillStore for DiscussSkills<'_> {
    async fn exists(&self, id: &str) -> Result<bool, ApplyFailure> {
        let operation = discuss_context_operation("getCustomSkill").ok_or(ApplyFailure::ContextUnavailable)?;
        match (operation.dispatch)(self.0.clone(), json!({"skillId": id})).await {
            Ok(value) => {
                let _: GetCustomSkillOutput =
                    serde_json::from_value(value).map_err(|_| ApplyFailure::ContextUnavailable)?;
                Ok(true)
            }
            Err(YachError::Discuss(DiscussError::UnknownCustomAsset)) => Ok(false),
            Err(_) => Err(ApplyFailure::ContextUnavailable),
        }
    }

    async fn create(&self, id: &str, contents: String) -> Result<(), ApplyFailure> {
        let operation = discuss_context_operation("createCustomSkill").ok_or(ApplyFailure::ContextUnavailable)?;
        let value = (operation.dispatch)(
            self.0.clone(),
            json!({
                "skillId": id, "name": id, "description": id,
                "files": [{"relativePath": "SKILL.md", "contents": contents}]
            }),
        )
        .await
        .map_err(|_| ApplyFailure::ContextUnavailable)?;
        let _: GetCustomSkillOutput = serde_json::from_value(value).map_err(|_| ApplyFailure::ContextUnavailable)?;
        Ok(())
    }
}

pub(super) async fn ensure_context_skill(
    context: &BusRpcContext,
    item: &str,
    revision: i64,
    payload: &ContextPayload,
) -> Result<String, ApplyFailure> {
    ensure_skill(&DiscussSkills(context), item, revision, payload).await
}

// --- context delivery (subtask 11) ---
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TeamMember {
    pub(crate) agent_id: String,
    pub(crate) name: String,
    job_title: String,
    pub(crate) body: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TeamEntry {
    pub(crate) leader_id: String,
    pub(crate) name: Option<String>,
    description: Option<String>,
    pub(crate) members: Option<Vec<TeamMember>>,
    pub(crate) skill_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct TeamCatalog {
    entries: Vec<TeamEntry>,
}

async fn dispatch(context: &BusRpcContext, name: &str, input: Value) -> Result<Value, YachError> {
    let operation = discuss_context_operation(name).ok_or(YachError::Discuss(DiscussError::UnknownCustomAsset))?;
    (operation.dispatch)(context.clone(), input).await
}

/// Read the same Team definitions used by Context composition without materializing them.
pub(crate) async fn read_context_teams(context: &BusRpcContext) -> Result<Vec<TeamEntry>, WorkshopError> {
    let catalog: TeamCatalog = serde_json::from_value(
        dispatch(context, "listTeamCatalog", json!({}))
            .await
            .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Dispatch(Box::new(error))))?,
    )
    .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Response(error)))?;
    Ok(catalog.entries)
}

/// Read a custom skill's stored bundle; built-in skills may not be available here.
#[derive(Deserialize)]
pub(crate) struct ContextSkillFile {
    #[serde(rename = "relativePath")]
    pub(crate) relative_path: String,
    pub(crate) contents: String,
}

#[derive(Deserialize)]
struct ContextSkillDetail {
    files: Vec<ContextSkillFile>,
}

#[derive(Deserialize)]
struct ContextSkillOutput {
    skill: ContextSkillDetail,
}

pub(crate) async fn read_context_skill(context: &BusRpcContext, id: &str) -> Result<Vec<ContextSkillFile>, ()> {
    let value = dispatch(context, "getCustomSkill", json!({"skillId": id}))
        .await
        .map_err(|_| ())?;
    let output: ContextSkillOutput = serde_json::from_value(value).map_err(|_| ())?;
    Ok(output.skill.files)
}

/// Preserve the base Team's order, appending only new linked skills in link order.
pub(crate) fn compose_context_skill_ids(mut base: Vec<String>, linked: &[String]) -> Vec<String> {
    for skill in linked {
        if !base.contains(skill) {
            base.push(skill.clone());
        }
    }
    base
}

pub(super) fn context_team_id(project: &str, base: &str) -> Result<String, ApplyFailure> {
    let short = project.get(..8).ok_or(ApplyFailure::InvalidContext)?;
    let mut id = String::from("workshop-");
    id.push_str(base);
    id.push('-');
    id.push_str(short);
    Ok(id)
}

/// Ensure the project-specific copy of a Team carries the selected Context skills.
pub(super) async fn ensure_context_team(
    context: &BusRpcContext,
    project: &str,
    base: &str,
    skill_ids: &[String],
) -> Result<String, WorkshopError> {
    let id = context_team_id(project, base).map_err(|_| WorkshopError::InvalidInput)?;
    let catalog = read_context_teams(context).await?;
    let original = catalog
        .iter()
        .find(|entry| entry.leader_id == base)
        .ok_or(WorkshopError::ContextUnavailable(ContextCompositionError::MissingTeam))?;
    let members = original
        .members
        .as_ref()
        .ok_or(WorkshopError::ContextUnavailable(ContextCompositionError::MissingTeam))?;
    let leader = members
        .iter()
        .find(|member| member.agent_id == base)
        .ok_or(WorkshopError::ContextUnavailable(ContextCompositionError::MissingTeam))?;
    match dispatch(context, "getCustomAgent", json!({"agentId": id})).await {
        Ok(value) => {
            let _: GetCustomAgentOutput = serde_json::from_value(value)
                .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Response(error)))?;
        }
        Err(YachError::Discuss(DiscussError::UnknownCustomAsset)) => {
            let value = dispatch(
                context,
                "createCustomAgent",
                json!({
                    "agentId": id, "name": leader.name, "jobTitle": leader.job_title,
                    "description": original.description.as_deref().unwrap_or(""), "body": leader.body,
                }),
            )
            .await
            .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Dispatch(Box::new(error))))?;
            let _: GetCustomAgentOutput = serde_json::from_value(value)
                .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Response(error)))?;
        }
        Err(error) => {
            return Err(WorkshopError::ContextUnavailable(ContextCompositionError::Dispatch(
                Box::new(error),
            )));
        }
    }
    let followers: Vec<_> = members
        .iter()
        .filter(|member| member.agent_id != base)
        .map(|member| member.agent_id.clone())
        .collect();
    let skills = original
        .skill_ids
        .clone()
        .ok_or(WorkshopError::ContextUnavailable(ContextCompositionError::MissingTeam))?;
    let skills = compose_context_skill_ids(skills, skill_ids);
    let operation = if catalog.iter().any(|entry| entry.leader_id == id) {
        "updateCustomTeam"
    } else {
        "createCustomTeam"
    };
    let value = dispatch(
        context,
        operation,
        json!({"leaderId": id, "displayName": leader.name, "followers": followers, "skills": skills}),
    )
    .await
    .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Dispatch(Box::new(error))))?;
    let _: SuccessOutput = serde_json::from_value(value)
        .map_err(|error| WorkshopError::ContextUnavailable(ContextCompositionError::Response(error)))?;
    Ok(id)
}

async fn ensure_skill(
    store: &dyn SkillStore,
    item: &str,
    revision: i64,
    payload: &ContextPayload,
) -> Result<String, ApplyFailure> {
    let mut id = String::from("workshop-context-");
    id.push_str(item);
    id.push_str("-r");
    id.push_str(&revision.to_string());
    materialize_skill(store, id, payload).await
}

// --- context trial (subtask 06) ---
pub(super) async fn ensure_trial_context_skill(
    context: &BusRpcContext,
    trial: &str,
    payload: &ContextPayload,
) -> Result<String, ApplyFailure> {
    let id = trial_context_id(trial);
    materialize_skill(&DiscussSkills(context), id, payload).await
}

fn trial_context_id(trial: &str) -> String {
    let mut id = String::from("workshop-trial-");
    id.push_str(trial);
    id
}

#[async_trait]
trait TrialTeamStore: Sync {
    async fn catalog(&self) -> Result<TeamCatalog, ApplyFailure>;
    async fn agent_exists(&self, id: &str) -> Result<bool, ApplyFailure>;
    async fn create_agent(&self, id: &str, leader: &TeamMember, description: &str) -> Result<(), ApplyFailure>;
    async fn create_team(&self, id: &str, name: &str, skill: &str) -> Result<(), ApplyFailure>;
}

#[async_trait]
impl TrialTeamStore for DiscussSkills<'_> {
    async fn catalog(&self) -> Result<TeamCatalog, ApplyFailure> {
        serde_json::from_value(
            dispatch(self.0, "listTeamCatalog", json!({}))
                .await
                .map_err(|_| ApplyFailure::ContextUnavailable)?,
        )
        .map_err(|_| ApplyFailure::ContextUnavailable)
    }

    async fn agent_exists(&self, id: &str) -> Result<bool, ApplyFailure> {
        match dispatch(self.0, "getCustomAgent", json!({"agentId": id})).await {
            Ok(value) => {
                let _: GetCustomAgentOutput =
                    serde_json::from_value(value).map_err(|_| ApplyFailure::ContextUnavailable)?;
                Ok(true)
            }
            Err(YachError::Discuss(DiscussError::UnknownCustomAsset)) => Ok(false),
            Err(_) => Err(ApplyFailure::ContextUnavailable),
        }
    }

    async fn create_agent(&self, id: &str, leader: &TeamMember, description: &str) -> Result<(), ApplyFailure> {
        let value = dispatch(
            self.0,
            "createCustomAgent",
            json!({"agentId": id, "name": leader.name,
            "jobTitle": leader.job_title, "description": description, "body": leader.body}),
        )
        .await
        .map_err(|_| ApplyFailure::ContextUnavailable)?;
        let _: GetCustomAgentOutput = serde_json::from_value(value).map_err(|_| ApplyFailure::ContextUnavailable)?;
        Ok(())
    }

    async fn create_team(&self, id: &str, name: &str, skill: &str) -> Result<(), ApplyFailure> {
        let value = dispatch(
            self.0,
            "createCustomTeam",
            json!({"leaderId": id, "displayName": name,
            "followers": [], "skills": [skill]}),
        )
        .await
        .map_err(|_| ApplyFailure::ContextUnavailable)?;
        let _: SuccessOutput = serde_json::from_value(value).map_err(|_| ApplyFailure::ContextUnavailable)?;
        Ok(())
    }
}

static TRIAL_TEAM_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn ensure_trial_context_team(
    context: &BusRpcContext,
    trial: &str,
    skill: &str,
) -> Result<String, ApplyFailure> {
    let _guard = TRIAL_TEAM_LOCK.lock().await;
    ensure_trial_team(&DiscussSkills(context), trial, skill).await
}

async fn ensure_trial_team(store: &dyn TrialTeamStore, trial: &str, skill: &str) -> Result<String, ApplyFailure> {
    let id = trial_context_id(trial);
    if id != skill {
        return Err(ApplyFailure::InvalidContext);
    }
    let catalog = store.catalog().await?;
    let base = super::researchers::spec(super::types::WorkshopRoom::Context).agent_id;
    let original = catalog
        .entries
        .iter()
        .find(|entry| entry.leader_id == base)
        .ok_or(ApplyFailure::ContextUnavailable)?;
    let leader = original
        .members
        .as_ref()
        .and_then(|members| members.iter().find(|member| member.agent_id == base))
        .ok_or(ApplyFailure::ContextUnavailable)?;
    if !store.agent_exists(&id).await? {
        store
            .create_agent(&id, leader, original.description.as_deref().unwrap_or(""))
            .await?;
    }
    if let Some(existing) = catalog.entries.iter().find(|entry| entry.leader_id == id) {
        let members = existing
            .members
            .as_ref()
            .ok_or(ApplyFailure::ContextUnavailable)?;
        let skills = existing
            .skill_ids
            .as_ref()
            .ok_or(ApplyFailure::ContextUnavailable)?;
        if members.len() != 1 || members[0].agent_id != id || skills.as_slice() != [skill] {
            return Err(ApplyFailure::InvalidContext);
        }
    } else {
        store.create_team(&id, &leader.name, skill).await?;
    }
    Ok(id)
}

async fn materialize_skill(
    store: &dyn SkillStore,
    id: String,
    payload: &ContextPayload,
) -> Result<String, ApplyFailure> {
    if !store.exists(&id).await? {
        let mut body = String::from("---\nname: ");
        body.push_str(&id);
        body.push_str("\ndescription: ");
        body.push_str(&id);
        body.push_str("\n---\n\n");
        body.push_str(&payload.instructions);
        body.push_str(labels::CONTEXT_GUIDANCE_HEADING);
        for guidance in &payload.guidance {
            body.push_str("\n- ");
            body.push_str(guidance);
        }
        body.push_str(labels::CONTEXT_KNOWLEDGE_HEADING);
        for knowledge in &payload.knowledge_ids {
            body.push_str("\n- ");
            body.push_str(knowledge);
        }
        store.create(&id, body).await?;
    }
    Ok(id)
}

// --- context delivery (subtask 11) ---
#[cfg(test)]
mod tests {
    use super::{ApplyFailure, ContextPayload, SkillStore, ensure_skill};
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake(Mutex<HashMap<String, String>>);
    #[async_trait]
    impl SkillStore for Fake {
        async fn exists(&self, id: &str) -> Result<bool, ApplyFailure> {
            Ok(self.0.lock().unwrap().contains_key(id))
        }
        async fn create(&self, id: &str, contents: String) -> Result<(), ApplyFailure> {
            self.0.lock().unwrap().insert(id.to_owned(), contents);
            Ok(())
        }
    }

    #[tokio::test]
    async fn revision_is_immutable_and_reused() {
        let store = Fake::default();
        let mut payload = ContextPayload {
            payload_version: 1,
            instructions: "first".into(),
            guidance: vec![],
            knowledge_ids: vec![],
        };
        let id = ensure_skill(&store, "item", 1, &payload).await.unwrap();
        payload.instructions = "changed".into();
        assert_eq!(ensure_skill(&store, "item", 1, &payload).await.unwrap(), id);
        assert!(store.0.lock().unwrap().get(&id).unwrap().contains("first"));
        assert_ne!(ensure_skill(&store, "item", 2, &payload).await.unwrap(), id);
    }

    // --- context trial (subtask 06) ---
    #[derive(Default)]
    struct TrialTeams {
        agents: Mutex<HashMap<String, String>>,
        teams: Mutex<HashMap<String, String>>,
    }

    #[async_trait]
    impl super::TrialTeamStore for TrialTeams {
        async fn catalog(&self) -> Result<super::TeamCatalog, ApplyFailure> {
            let mut entries = vec![
                serde_json::json!({"leaderId": "context-researcher", "description": "research",
                "members": [{"agentId": "context-researcher", "name": "Researcher", "jobTitle": "Research", "body": "original body"}], "skillIds": ["base-skill"]}),
            ];
            for (id, skill) in self.teams.lock().unwrap().iter() {
                entries.push(serde_json::json!({"leaderId": id, "description": "research",
                    "members": [{"agentId": id, "name": "Researcher", "jobTitle": "Research", "body": "original body"}], "skillIds": [skill]}));
            }
            Ok(serde_json::from_value(serde_json::json!({"entries": entries})).unwrap())
        }
        async fn agent_exists(&self, id: &str) -> Result<bool, ApplyFailure> {
            Ok(self.agents.lock().unwrap().contains_key(id))
        }
        async fn create_agent(&self, id: &str, leader: &super::TeamMember, _: &str) -> Result<(), ApplyFailure> {
            assert!(
                self.agents
                    .lock()
                    .unwrap()
                    .insert(id.into(), leader.body.clone())
                    .is_none()
            );
            Ok(())
        }
        async fn create_team(&self, id: &str, _: &str, skill: &str) -> Result<(), ApplyFailure> {
            assert!(
                self.teams
                    .lock()
                    .unwrap()
                    .insert(id.into(), skill.into())
                    .is_none()
            );
            Ok(())
        }
    }

    #[tokio::test]
    async fn trial_teams_are_isolated_and_reused_without_changing_project_teams() {
        let store = TrialTeams::default();
        store
            .teams
            .lock()
            .unwrap()
            .insert("workshop-context-researcher-project1".into(), "project-skill".into());
        assert_eq!(
            super::ensure_trial_team(&store, "first", "workshop-trial-first")
                .await
                .unwrap(),
            "workshop-trial-first"
        );
        assert_eq!(
            super::ensure_trial_team(&store, "second", "workshop-trial-second")
                .await
                .unwrap(),
            "workshop-trial-second"
        );
        assert_eq!(
            super::ensure_trial_team(&store, "first", "workshop-trial-first")
                .await
                .unwrap(),
            "workshop-trial-first"
        );
        let teams = store.teams.lock().unwrap();
        assert_eq!(
            teams.get("workshop-context-researcher-project1").unwrap(),
            "project-skill"
        );
        assert_eq!(teams.get("workshop-trial-first").unwrap(), "workshop-trial-first");
        assert_eq!(teams.get("workshop-trial-second").unwrap(), "workshop-trial-second");
        assert_eq!(teams.len(), 3);
        drop(teams);
        let agents = store.agents.lock().unwrap();
        assert_eq!(agents.get("workshop-trial-first").unwrap(), "original body");
        assert_eq!(agents.get("workshop-trial-second").unwrap(), "original body");
    }

    #[tokio::test]
    async fn trial_team_rejects_a_different_skill() {
        let store = TrialTeams::default();
        assert_eq!(
            super::ensure_trial_team(&store, "first", "workshop-trial-second").await,
            Err(ApplyFailure::InvalidContext)
        );
        assert!(store.teams.lock().unwrap().is_empty());
    }
}
