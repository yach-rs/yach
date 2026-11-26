use std::sync::LazyLock;

use corv::{
    AgentDefinition, AgentId, AgentRole, AssetLibrary, SkillBundleFile, SkillDefinition, SkillId, TeamDefinition,
};
use semver::Version;

const CHIEF_OF_STAFF_NAME: &str = "Sonya";
const CHIEF_OF_STAFF_JOB_TITLE: &str = "Chief of Staff";
const CHIEF_OF_STAFF_DESCRIPTION: &str = "Sonya helps you guide your team to build the right thing… correctly.";

const PHASE_RESEARCHER_NAME: &str = "Vera";
const PHASE_RESEARCHER_TITLE: &str = "Project work researcher";
const PHASE_RESEARCHER_DESCRIPTION: &str = "Vera helps you shape your team, ticket phases, tasks and publication.";

const CONTEXT_RESEARCHER_NAME: &str = "Clara";
const CONTEXT_RESEARCHER_TITLE: &str = "Project context researcher";
const CONTEXT_RESEARCHER_DESCRIPTION: &str =
    "Clara helps you keep your project context: vault documents, context sets and gaps.";

const MACHINES_RESEARCHER_NAME: &str = "Mira";
const MACHINES_RESEARCHER_TITLE: &str = "Project machines researcher";
const MACHINES_RESEARCHER_DESCRIPTION: &str =
    "Mira helps you keep your project machines: machine placement, delivery ports and provider limits.";

const CANVAS_BUILDER_TITLE: &str = "Canvas builder";
const CANVAS_BUILDER_DESCRIPTION: &str = "Author and upload Yach ticket and project canvas layouts.";

const ONBOARDING_TITLE: &str = "Onboarding";
const ONBOARDING_DESCRIPTION: &str = "Walk a new Yach user through first touch in the welcome chat.";

const STAGE_BUILDER_TITLE: &str = "Stage Builder";
const STAGE_BUILDER_DESCRIPTION: &str = "Use when designing or revising Yach ticket stages, choosing Flow nodes or gates, or turning an existing workflow into a Workshop stage set.";
const BUILD_IMPORT_TITLE: &str = "Build Import";
const BUILD_IMPORT_DESCRIPTION: &str = "Use when translating a user-named GitHub workflow into a Yach build or copying build commands into an authored Flow.";

static TEAMS: LazyLock<Vec<TeamDefinition>> = LazyLock::new(|| {
    vec![
        TeamDefinition {
            leader: AgentId::new("chief-of-staff").unwrap(),
            followers: Vec::new(),
            skills: vec![
                SkillId::new("canvas-builder").unwrap(),
                SkillId::new("onboarding").unwrap(),
            ],
            version: Version::new(0, 3, 0),
        },
        TeamDefinition {
            leader: AgentId::new("phase-researcher").unwrap(),
            followers: Vec::new(),
            skills: vec![
                SkillId::new("stage-builder").unwrap(),
                SkillId::new("build-import").unwrap(),
            ],
            version: Version::new(0, 3, 1),
        },
        TeamDefinition {
            leader: AgentId::new("context-researcher").unwrap(),
            followers: Vec::new(),
            skills: Vec::new(),
            version: Version::new(0, 3, 0),
        },
        TeamDefinition {
            leader: AgentId::new("machines-researcher").unwrap(),
            followers: Vec::new(),
            skills: Vec::new(),
            version: Version::new(0, 3, 0),
        },
    ]
});

static AGENTS: LazyLock<Vec<AgentDefinition>> = LazyLock::new(|| {
    vec![
        AgentDefinition {
            id: AgentId::new("chief-of-staff").unwrap(),
            version: Version::new(0, 3, 0),
            role: AgentRole::Leader,
            name: CHIEF_OF_STAFF_NAME,
            job_title: CHIEF_OF_STAFF_JOB_TITLE,
            description: CHIEF_OF_STAFF_DESCRIPTION,
            body: include_str!("../../../content/agents/chief-of-staff.md"),
        },
        AgentDefinition {
            id: AgentId::new("phase-researcher").unwrap(),
            version: Version::new(0, 3, 1),
            role: AgentRole::Leader,
            name: PHASE_RESEARCHER_NAME,
            job_title: PHASE_RESEARCHER_TITLE,
            description: PHASE_RESEARCHER_DESCRIPTION,
            body: include_str!("../../../content/agents/phase-researcher.md"),
        },
        AgentDefinition {
            id: AgentId::new("context-researcher").unwrap(),
            version: Version::new(0, 3, 0),
            role: AgentRole::Leader,
            name: CONTEXT_RESEARCHER_NAME,
            job_title: CONTEXT_RESEARCHER_TITLE,
            description: CONTEXT_RESEARCHER_DESCRIPTION,
            body: include_str!("../../../content/agents/context-researcher.md"),
        },
        AgentDefinition {
            id: AgentId::new("machines-researcher").unwrap(),
            version: Version::new(0, 3, 0),
            role: AgentRole::Leader,
            name: MACHINES_RESEARCHER_NAME,
            job_title: MACHINES_RESEARCHER_TITLE,
            description: MACHINES_RESEARCHER_DESCRIPTION,
            body: include_str!("../../../content/agents/machines-researcher.md"),
        },
    ]
});

static SKILLS: LazyLock<Vec<SkillDefinition>> = LazyLock::new(|| {
    vec![
        SkillDefinition::new(
            SkillId::new("canvas-builder").unwrap(),
            Version::new(0, 1, 0),
            CANVAS_BUILDER_TITLE,
            CANVAS_BUILDER_DESCRIPTION,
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
            ONBOARDING_TITLE,
            ONBOARDING_DESCRIPTION,
            vec![
                SkillBundleFile::new("SKILL.md", include_str!("../../../content/skills/onboarding/SKILL.md")).unwrap(),
            ],
        )
        .unwrap(),
        SkillDefinition::new(
            SkillId::new("stage-builder").unwrap(),
            Version::new(0, 1, 1),
            STAGE_BUILDER_TITLE,
            STAGE_BUILDER_DESCRIPTION,
            vec![
                SkillBundleFile::new(
                    "SKILL.md",
                    include_str!("../../../content/skills/stage-builder/SKILL.md"),
                )
                .unwrap(),
            ],
        )
        .unwrap(),
        SkillDefinition::new(
            SkillId::new("build-import").unwrap(),
            Version::new(0, 1, 0),
            BUILD_IMPORT_TITLE,
            BUILD_IMPORT_DESCRIPTION,
            vec![
                SkillBundleFile::new(
                    "SKILL.md",
                    include_str!("../../../content/skills/build-import/SKILL.md"),
                )
                .unwrap(),
            ],
        )
        .unwrap(),
    ]
});

/// Supplies Yach's embedded content to Corv.
pub fn library() -> AssetLibrary {
    AssetLibrary::new(&AGENTS, &SKILLS, &[], &TEAMS)
}
