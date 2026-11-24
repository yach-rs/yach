use corv::{AgentId, DiscussError, ImportCustomAgentFromUrlInput, ImportCustomSkillFromUrlInput, SkillId};
use serde::Serialize;
use url::Url;

use crate::labels::workshop as labels;
use hades::utils::agents;

use super::library::{EntryKind, EntryOrigin, LibraryEntry};
use super::markdown::{MarkdownError, parse_markdown};

/// The editable fields for an intake, before identity resolution.
pub(super) enum IntakeSource {
    Markdown {
        kind: EntryKind,
        id: String,
        document: String,
        job_title: String,
    },
    Url {
        kind: EntryKind,
        url: String,
        id: Option<String>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(super) enum IntakeError {
    #[error("{}", labels::TEAM_INTAKE_ID_INVALID)]
    InvalidId,
    #[error("{}", labels::TEAM_INTAKE_URL_INVALID)]
    InvalidUrl,
    #[error("{}", labels::TEAM_INTAKE_BUILTIN)]
    BuiltinCollision,
    #[error("{}", labels::TEAM_INTAKE_CONFIRM)]
    ConfirmationRequired,
    #[error(transparent)]
    Markdown(#[from] MarkdownError),
    #[error("{}", labels::TEAM_INTAKE_FAILED)]
    Discuss(#[source] DiscussError),
}

impl From<DiscussError> for IntakeError {
    fn from(error: DiscussError) -> Self {
        match error {
            DiscussError::CustomAssetIdCollision => Self::BuiltinCollision,
            other => Self::Discuss(other),
        }
    }
}

pub(super) enum IntakePrecheck {
    Fresh,
    NeedsReplacementConfirmation { id: String, name: String },
}

/// Holds the exact source and identity checked for replacement.
pub(super) struct PreparedIntake {
    source: IntakeSource,
    id: String,
    existing: Option<LibraryEntry>,
}

// Corv does not export its generated CRUD inputs or CustomSkillBundleFile.
// These serialize to the same public bus operation payloads.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentInput {
    pub(super) agent_id: Option<String>,
    pub(super) name: String,
    pub(super) job_title: String,
    pub(super) description: String,
    pub(super) body: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillFile {
    pub(super) relative_path: String,
    pub(super) contents: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SkillInput {
    pub(super) skill_id: Option<String>,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) files: Vec<SkillFile>,
}

pub(super) enum IntakeDispatch {
    CreateAgent(AgentInput),
    UpdateAgent(AgentInput),
    CreateSkill(SkillInput),
    UpdateSkill(SkillInput),
    ImportAgent(ImportCustomAgentFromUrlInput),
    ImportSkill(ImportCustomSkillFromUrlInput),
}

impl IntakeSource {
    /// Resolves and validates the identity, rejects built-ins, and checks the supplied custom list.
    pub(super) fn prepare(self, entries: &[LibraryEntry]) -> Result<PreparedIntake, IntakeError> {
        let (kind, id) = match &self {
            Self::Markdown { kind, id, .. } => (*kind, id.clone()),
            Self::Url { kind, url, id } => {
                let parsed = Url::parse(url).map_err(|_| IntakeError::InvalidUrl)?;
                let resolved = match id {
                    Some(id) => id.clone(),
                    None => parsed
                        .path_segments()
                        .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
                        .map(|part| part.strip_suffix(".md").unwrap_or(part).to_owned())
                        .ok_or(IntakeError::InvalidUrl)?,
                };
                (*kind, resolved)
            }
        };
        match kind {
            EntryKind::Agent => {
                AgentId::new(&id).map_err(|_| IntakeError::InvalidId)?;
            }
            EntryKind::Skill => {
                SkillId::new(&id).map_err(|_| IntakeError::InvalidId)?;
            }
        }
        let catalog = agents::library();
        let builtin = match kind {
            EntryKind::Agent => catalog.agents_for().any(|item| item.id.as_ref() == id),
            EntryKind::Skill => catalog.skills_for().any(|item| item.id.as_ref() == id),
        };
        if builtin {
            return Err(IntakeError::BuiltinCollision);
        }
        let existing = entries
            .iter()
            .find(|entry| entry.kind == kind && entry.origin == EntryOrigin::Custom && entry.id == id)
            .cloned();
        Ok(PreparedIntake {
            source: self,
            id,
            existing,
        })
    }
}

impl PreparedIntake {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn precheck(&self) -> IntakePrecheck {
        match &self.existing {
            Some(entry) => IntakePrecheck::NeedsReplacementConfirmation {
                id: entry.id.clone(),
                name: entry.name.clone(),
            },
            None => IntakePrecheck::Fresh,
        }
    }

    /// Builds the write request only after any required replacement is confirmed.
    pub(super) fn dispatch(self, confirmed: bool) -> Result<IntakeDispatch, IntakeError> {
        let replacing = self.existing.is_some();
        if replacing && !confirmed {
            return Err(IntakeError::ConfirmationRequired);
        }
        match self.source {
            IntakeSource::Url {
                kind: EntryKind::Agent,
                url,
                ..
            } => Ok(IntakeDispatch::ImportAgent(ImportCustomAgentFromUrlInput {
                agent_id: Some(self.id),
                url,
            })),
            IntakeSource::Url {
                kind: EntryKind::Skill,
                url,
                ..
            } => Ok(IntakeDispatch::ImportSkill(ImportCustomSkillFromUrlInput {
                skill_id: Some(self.id),
                url,
            })),
            IntakeSource::Markdown {
                kind,
                document,
                job_title,
                ..
            } => {
                let (name, description, body) = parse_markdown(&document)?;
                match kind {
                    EntryKind::Agent => {
                        let input = AgentInput {
                            agent_id: Some(self.id),
                            name,
                            job_title,
                            description,
                            body: body.to_owned(),
                        };
                        Ok(if replacing {
                            IntakeDispatch::UpdateAgent(input)
                        } else {
                            IntakeDispatch::CreateAgent(input)
                        })
                    }
                    EntryKind::Skill => {
                        let input = SkillInput {
                            skill_id: Some(self.id),
                            name,
                            description,
                            files: vec![SkillFile {
                                relative_path: "SKILL.md".to_owned(),
                                contents: document,
                            }],
                        };
                        Ok(if replacing {
                            IntakeDispatch::UpdateSkill(input)
                        } else {
                            IntakeDispatch::CreateSkill(input)
                        })
                    }
                }
            }
        }
    }
}
