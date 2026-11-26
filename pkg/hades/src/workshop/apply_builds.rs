//! Validate build definitions when applying them to a project.

use std::path::{Component, Path};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::labels::builds as labels;

use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::types::{BuildPayload, BuildScope, LinkRow, RoomPayload, WorkRevision};

const MAX_NAME_BYTES: usize = 200;
const MAX_STEPS: usize = 64;
const MAX_INTERPRETER_BYTES: usize = 64;
const MAX_CWD_BYTES: usize = 512;
const MAX_STEP_BYTES: usize = 65_536;

/// A malformed build definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuildValidationError {
    /// The name is blank or exceeds 200 bytes.
    #[error("{}", labels::INVALID_NAME)]
    Name,
    /// The build has no steps or more than 64 steps.
    #[error("{}", labels::INVALID_STEPS)]
    Steps,
    /// A step command is blank.
    #[error("{}", labels::INVALID_COMMAND)]
    Command,
    /// A step interpreter is blank or exceeds 64 bytes.
    #[error("{}", labels::INVALID_INTERPRETER)]
    Interpreter,
    /// A step's working directory exceeds 512 bytes, is absolute, or contains `..`.
    #[error("{}", labels::INVALID_CWD)]
    Cwd,
    /// The aggregate step bytes exceed 64 KiB.
    #[error("{}", labels::INPUT_TOO_LARGE)]
    Size,
    /// A project-scoped build cannot be applied to a project.
    #[error("{}", labels::INVALID_SCOPE)]
    Scope,
}

impl BuildValidationError {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "build_invalid_name",
            Self::Steps => "build_invalid_steps",
            Self::Command => "build_invalid_command",
            Self::Interpreter => "build_invalid_interpreter",
            Self::Cwd => "build_invalid_cwd",
            Self::Size => "build_input_too_large",
            Self::Scope => "build_invalid_scope",
        }
    }
}

pub(crate) fn validate_build(payload: &BuildPayload) -> Result<(), BuildValidationError> {
    if payload.name.trim().is_empty() || payload.name.len() > MAX_NAME_BYTES {
        return Err(BuildValidationError::Name);
    }
    if payload.steps.is_empty() || payload.steps.len() > MAX_STEPS {
        return Err(BuildValidationError::Steps);
    }
    let mut total = 0usize;
    for step in &payload.steps {
        if step.command.trim().is_empty() {
            return Err(BuildValidationError::Command);
        }
        if step.interpreter.trim().is_empty() || step.interpreter.len() > MAX_INTERPRETER_BYTES {
            return Err(BuildValidationError::Interpreter);
        }
        let cwd = step.cwd.as_deref().unwrap_or_default();
        if cwd.len() > MAX_CWD_BYTES
            || Path::new(cwd)
                .components()
                .any(|part| matches!(part, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(BuildValidationError::Cwd);
        }
        total = total
            .saturating_add(step.command.len())
            .saturating_add(step.interpreter.len())
            .saturating_add(cwd.len());
        if total > MAX_STEP_BYTES {
            return Err(BuildValidationError::Size);
        }
    }
    Ok(())
}

pub(super) struct BuildApplier;

#[async_trait]
impl RoomApplier for BuildApplier {
    async fn apply(
        &self,
        _: &ApplyContext<'_>,
        _: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        let RoomPayload::Build(payload) = &revision.payload else {
            return Err(ApplyFailure::InvalidStage);
        };
        validate_build(payload)?;
        if !matches!(payload.scope, BuildScope::Global) {
            return Err(BuildValidationError::Scope.into());
        }
        Ok(AppliedTarget::Build {
            revision: revision.revision,
        })
    }
}
