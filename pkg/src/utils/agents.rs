use std::sync::LazyLock;

use corv::{
    AgentDefinition, AgentId, AgentRole, AssetLibrary, SkillBundleFile, SkillDefinition, SkillId, TeamDefinition,
};
use semver::Version;

use crate::application_ui::labels::content as labels;

static AGENTS: LazyLock<Vec<AgentDefinition>> = LazyLock::new(|| {
    let mut agents = vec![AgentDefinition {
        id: AgentId::new("chief-of-staff").unwrap(),
        version: Version::new(0, 1, 2),
        role: AgentRole::Leader,
        name: labels::CHIEF_OF_STAFF_NAME,
        job_title: labels::CHIEF_OF_STAFF_JOB_TITLE,
        description: labels::CHIEF_OF_STAFF_DESCRIPTION,
        body: include_str!("../../content/agents/chief-of-staff.md"),
    }];
    agents.extend(researchers::definitions());
    agents
});

mod researchers {
    use corv::{AgentDefinition, AgentId, AgentRole};
    use semver::Version;

    use crate::application_ui::labels::workshop as labels;

    pub(super) fn definitions() -> [AgentDefinition; 5] {
        [
            researcher(
                "stage-researcher",
                labels::STAGE_RESEARCHER_NAME,
                labels::STAGE_RESEARCHER_TITLE,
                labels::STAGE_RESEARCHER_DESCRIPTION,
                include_str!("../../content/agents/stage-researcher.md"),
            ),
            researcher(
                "task-researcher",
                labels::TASK_RESEARCHER_NAME,
                labels::TASK_RESEARCHER_TITLE,
                labels::TASK_RESEARCHER_DESCRIPTION,
                include_str!("../../content/agents/task-researcher.md"),
            ),
            researcher(
                "publication-researcher",
                labels::PUBLICATION_RESEARCHER_NAME,
                labels::PUBLICATION_RESEARCHER_TITLE,
                labels::PUBLICATION_RESEARCHER_DESCRIPTION,
                include_str!("../../content/agents/publication-researcher.md"),
            ),
            researcher(
                "context-researcher",
                labels::CONTEXT_RESEARCHER_NAME,
                labels::CONTEXT_RESEARCHER_TITLE,
                labels::CONTEXT_RESEARCHER_DESCRIPTION,
                include_str!("../../content/agents/context-researcher.md"),
            ),
            researcher(
                "terrain-researcher",
                labels::TERRAIN_RESEARCHER_NAME,
                labels::TERRAIN_RESEARCHER_TITLE,
                labels::TERRAIN_RESEARCHER_DESCRIPTION,
                include_str!("../../content/agents/terrain-researcher.md"),
            ),
        ]
    }

    fn researcher(
        id: &'static str,
        name: &'static str,
        job_title: &'static str,
        description: &'static str,
        body: &'static str,
    ) -> AgentDefinition {
        AgentDefinition {
            id: AgentId::new(id).unwrap(),
            version: Version::new(0, 1, 0),
            role: AgentRole::Leader,
            name,
            job_title,
            description,
            body,
        }
    }
}

static SKILLS: LazyLock<Vec<SkillDefinition>> = LazyLock::new(|| {
    vec![
        SkillDefinition::new(
            SkillId::new("canvas-builder").unwrap(),
            Version::new(0, 1, 0),
            labels::CANVAS_BUILDER_TITLE,
            labels::CANVAS_BUILDER_DESCRIPTION,
            vec![
                SkillBundleFile::new("SKILL.md", include_str!("../../content/skills/canvas-builder/SKILL.md")).unwrap(),
            ],
        )
        .unwrap(),
        SkillDefinition::new(
            SkillId::new("onboarding").unwrap(),
            Version::new(0, 1, 0),
            labels::ONBOARDING_TITLE,
            labels::ONBOARDING_DESCRIPTION,
            vec![SkillBundleFile::new("SKILL.md", include_str!("../../content/skills/onboarding/SKILL.md")).unwrap()],
        )
        .unwrap(),
    ]
});

static TEAMS: LazyLock<Vec<TeamDefinition>> = LazyLock::new(|| {
    vec![
        TeamDefinition {
            leader: AgentId::new("chief-of-staff").unwrap(),
            followers: Vec::new(),
            skills: vec![
                SkillId::new("canvas-builder").unwrap(),
                SkillId::new("onboarding").unwrap(),
            ],
            version: Version::new(0, 2, 2),
        },
        researcher_team("stage-researcher"),
        researcher_team("task-researcher"),
        researcher_team("publication-researcher"),
        researcher_team("context-researcher"),
        researcher_team("terrain-researcher"),
    ]
});

fn researcher_team(id: &'static str) -> TeamDefinition {
    TeamDefinition {
        leader: AgentId::new(id).unwrap(),
        followers: Vec::new(),
        skills: Vec::new(),
        version: Version::new(0, 1, 0),
    }
}

/// Supplies Yach's embedded content to Corv.
pub(crate) fn library() -> AssetLibrary {
    AssetLibrary::new(&AGENTS, &SKILLS, &[], &TEAMS)
}

#[cfg(test)]
mod tests {
    use corv::AgentRole;
    use semver::Version;

    use super::library;

    #[test]
    fn catalog_contains_sonya_and_five_single_researcher_teams() {
        let catalog = library();
        let agents: Vec<_> = catalog.agents_for().collect();
        let teams: Vec<_> = catalog.teams_for().collect();
        let skills: Vec<_> = catalog.skills_for().collect();
        assert_eq!(agents.len(), 6);
        assert_eq!(teams.len(), 6);
        assert_eq!(agents[0].id.as_ref(), "chief-of-staff");
        assert_eq!(agents[0].role, AgentRole::Leader);
        assert_eq!(agents[0].version, Version::new(0, 1, 2));
        assert_eq!(agents[0].body, include_str!("../../content/agents/chief-of-staff.md"));
        assert_eq!(teams[0].leader, agents[0].id);
        assert_eq!(teams[0].version, Version::new(0, 2, 2));
        assert!(teams[0].followers.is_empty());
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].id.as_ref(), "canvas-builder");
        assert_eq!(skills[0].version, Version::new(0, 1, 0));
        assert_eq!(skills[1].id.as_ref(), "onboarding");
        assert_eq!(skills[1].version, Version::new(0, 1, 0));
        assert_eq!(
            skills[1].bundle[0].contents,
            include_str!("../../content/skills/onboarding/SKILL.md")
        );
        assert_eq!(teams[0].skills, vec![skills[0].id.clone(), skills[1].id.clone()]);
        assert_eq!(skills[0].bundle[0].relative_path, "SKILL.md");
        assert_eq!(
            skills[0].bundle[0].contents,
            include_str!("../../content/skills/canvas-builder/SKILL.md")
        );
        assert_eq!(catalog.commands_for().count(), 0);
    }
}
