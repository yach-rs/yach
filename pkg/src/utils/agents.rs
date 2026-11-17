use std::sync::LazyLock;

use corv::{
    AgentDefinition, AgentId, AgentRole, AssetLibrary, SkillBundleFile, SkillDefinition, SkillId, TeamDefinition,
};
use semver::Version;

use crate::application_ui::labels::content as labels;

static AGENTS: LazyLock<Vec<AgentDefinition>> = LazyLock::new(|| {
    vec![AgentDefinition {
        id: AgentId::new("chief-of-staff").unwrap(),
        version: Version::new(0, 1, 2),
        role: AgentRole::Leader,
        name: labels::CHIEF_OF_STAFF_NAME,
        job_title: labels::CHIEF_OF_STAFF_JOB_TITLE,
        description: labels::CHIEF_OF_STAFF_DESCRIPTION,
        body: include_str!("../../content/agents/chief-of-staff.md"),
    }]
});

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
    vec![TeamDefinition {
        leader: AgentId::new("chief-of-staff").unwrap(),
        followers: Vec::new(),
        skills: vec![
            SkillId::new("canvas-builder").unwrap(),
            SkillId::new("onboarding").unwrap(),
        ],
        version: Version::new(0, 2, 2),
    }]
});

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
    fn catalog_contains_only_sonyas_consistent_team() {
        let catalog = library();
        let agents: Vec<_> = catalog.agents_for().collect();
        let teams: Vec<_> = catalog.teams_for().collect();
        let skills: Vec<_> = catalog.skills_for().collect();
        assert_eq!(agents.len(), 1);
        assert_eq!(teams.len(), 1);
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
