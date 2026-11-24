use std::sync::LazyLock;

use corv::{
    AgentDefinition, AgentId, AgentRole, AssetLibrary, SkillBundleFile, SkillDefinition, SkillId, TeamDefinition,
};
use semver::Version;

use super::prompts;

static AGENTS: LazyLock<Vec<AgentDefinition>> = LazyLock::new(|| {
    let mut agents = vec![AgentDefinition {
        id: AgentId::new("chief-of-staff").unwrap(),
        version: Version::new(0, 1, 2),
        role: AgentRole::Leader,
        name: prompts::CHIEF_OF_STAFF_NAME,
        job_title: prompts::CHIEF_OF_STAFF_JOB_TITLE,
        description: prompts::CHIEF_OF_STAFF_DESCRIPTION,
        body: include_str!("../../../content/agents/chief-of-staff.md"),
    }];
    agents.extend(researchers::definitions());
    agents
});

mod researchers {
    use corv::{AgentDefinition, AgentId, AgentRole};
    use semver::Version;

    use super::super::prompts;

    /// One researcher per Workshop tab colour: green (Team and Phases), yellow (Context), cyan (Machines).
    pub(super) fn definitions() -> [AgentDefinition; 3] {
        [
            researcher(
                "phase-researcher",
                Version::new(0, 1, 0),
                prompts::PHASE_RESEARCHER_NAME,
                prompts::PHASE_RESEARCHER_TITLE,
                prompts::PHASE_RESEARCHER_DESCRIPTION,
                include_str!("../../../content/agents/phase-researcher.md"),
            ),
            researcher(
                "context-researcher",
                Version::new(0, 1, 1),
                prompts::CONTEXT_RESEARCHER_NAME,
                prompts::CONTEXT_RESEARCHER_TITLE,
                prompts::CONTEXT_RESEARCHER_DESCRIPTION,
                include_str!("../../../content/agents/context-researcher.md"),
            ),
            researcher(
                "machines-researcher",
                Version::new(0, 1, 0),
                prompts::MACHINES_RESEARCHER_NAME,
                prompts::MACHINES_RESEARCHER_TITLE,
                prompts::MACHINES_RESEARCHER_DESCRIPTION,
                include_str!("../../../content/agents/machines-researcher.md"),
            ),
        ]
    }

    fn researcher(
        id: &'static str,
        version: Version,
        name: &'static str,
        job_title: &'static str,
        description: &'static str,
        body: &'static str,
    ) -> AgentDefinition {
        AgentDefinition {
            id: AgentId::new(id).unwrap(),
            version,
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
            prompts::CANVAS_BUILDER_TITLE,
            prompts::CANVAS_BUILDER_DESCRIPTION,
            vec![
                SkillBundleFile::new(
                    "SKILL.md",
                    include_str!("../../../content/skills/canvas-builder/SKILL.md"),
                )
                .unwrap(),
            ],
        )
        .unwrap(),
        SkillDefinition::new(
            SkillId::new("onboarding").unwrap(),
            Version::new(0, 1, 0),
            prompts::ONBOARDING_TITLE,
            prompts::ONBOARDING_DESCRIPTION,
            vec![
                SkillBundleFile::new("SKILL.md", include_str!("../../../content/skills/onboarding/SKILL.md")).unwrap(),
            ],
        )
        .unwrap(),
        SkillDefinition::new(
            SkillId::new("stage-builder").unwrap(),
            Version::new(0, 1, 1),
            prompts::STAGE_BUILDER_TITLE,
            prompts::STAGE_BUILDER_DESCRIPTION,
            vec![
                SkillBundleFile::new(
                    "SKILL.md",
                    include_str!("../../../content/skills/stage-builder/SKILL.md"),
                )
                .unwrap(),
            ],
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
        TeamDefinition {
            leader: AgentId::new("phase-researcher").unwrap(),
            followers: Vec::new(),
            skills: vec![SkillId::new("stage-builder").unwrap()],
            version: Version::new(0, 1, 0),
        },
        researcher_team("context-researcher"),
        researcher_team("machines-researcher"),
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
pub fn library() -> AssetLibrary {
    AssetLibrary::new(&AGENTS, &SKILLS, &[], &TEAMS)
}

#[cfg(test)]
mod tests {
    use corv::AgentRole;
    use semver::Version;

    use super::library;

    #[test]
    fn catalog_contains_sonya_and_three_single_researcher_teams() {
        let catalog = library();
        let agents: Vec<_> = catalog.agents_for().collect();
        let teams: Vec<_> = catalog.teams_for().collect();
        let skills: Vec<_> = catalog.skills_for().collect();
        assert_eq!(agents.len(), 4);
        assert_eq!(teams.len(), 4);
        assert_eq!(agents[0].id.as_ref(), "chief-of-staff");
        assert_eq!(agents[0].role, AgentRole::Leader);
        assert_eq!(agents[0].version, Version::new(0, 1, 2));
        assert_eq!(
            agents[0].body,
            include_str!("../../../content/agents/chief-of-staff.md")
        );
        assert_eq!(teams[0].leader, agents[0].id);
        assert_eq!(teams[0].version, Version::new(0, 2, 2));
        assert!(teams[0].followers.is_empty());
        assert_eq!(skills.len(), 3);
        assert_eq!(skills[0].id.as_ref(), "canvas-builder");
        assert_eq!(skills[0].version, Version::new(0, 1, 0));
        assert_eq!(skills[1].id.as_ref(), "onboarding");
        assert_eq!(skills[1].version, Version::new(0, 1, 0));
        assert_eq!(
            skills[1].bundle[0].contents,
            include_str!("../../../content/skills/onboarding/SKILL.md")
        );
        assert_eq!(teams[0].skills, vec![skills[0].id.clone(), skills[1].id.clone()]);
        assert_eq!(skills[0].bundle[0].relative_path, "SKILL.md");
        assert_eq!(
            skills[0].bundle[0].contents,
            include_str!("../../../content/skills/canvas-builder/SKILL.md")
        );
        assert_eq!(catalog.commands_for().count(), 0);
    }

    #[test]
    fn phase_researcher_team_bundles_stage_builder() {
        let catalog = library();
        let team = catalog
            .teams_for()
            .find(|team| team.leader.as_ref() == "phase-researcher")
            .unwrap();
        let agent = catalog
            .agents_for()
            .find(|agent| agent.id == team.leader)
            .unwrap();
        let skill = catalog
            .skills_for()
            .find(|skill| skill.id.as_ref() == "stage-builder")
            .unwrap();
        assert_eq!(team.version, Version::new(0, 1, 0));
        assert_eq!(agent.version, Version::new(0, 1, 0));
        assert_eq!(skill.version, Version::new(0, 1, 1));
        assert_eq!(team.skills, vec![skill.id.clone()]);
    }
}
