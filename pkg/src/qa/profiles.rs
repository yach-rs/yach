//! Named QA profiles: state a session starts from, seeded before its window opens.

use std::env::current_dir;
use std::path::Path;

use aves::bus::BusRpcContext;
use clap::ValueEnum;

use crate::project::{CreateProjectInput, dispatch_create_project};
use crate::ticket::{CreateJustDoItInput, dispatch_create_just_do_it};
use crate::user::{GetUserStateInput, UserState, dispatch_get_user_state, write_qa_user};
use crate::utils::error::YachError;

/// Provider recorded for the profile user and its tickets; OpenCode is the initial harness.
const PROVIDER: &str = "opencode";
const TICKETS: [&str; 2] = ["Tidy the README", "Make the flaky test reliable"];

/// A starting state for a QA session.
#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Profile {
    /// Onboarding finished, this repository as a project, and two unlaunched Just do it tickets.
    Onboarded,
}

impl Profile {
    /// Seeds the profile once; a session whose onboarding already finished is left as it is.
    pub(super) async fn seed(self, config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
        match self {
            Self::Onboarded => onboarded(config_dir, requests).await,
        }
    }
}

async fn onboarded(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    let current = dispatch_get_user_state(requests, GetUserStateInput {})
        .await?
        .state;
    if current.first_touch.finished {
        return Ok(());
    }
    let mut user = UserState {
        display_name: Some("QA".to_owned()),
        avatar_letter: Some("Q".to_owned()),
        identity_collected: true,
        ..UserState::default()
    };
    user.first_touch.finished = true;
    user.first_touch.provider_connected = true;
    user.first_touch.selected_provider = Some(PROVIDER.to_owned());
    write_qa_user(config_dir, &user).await?;

    let root_path = current_dir()?.to_string_lossy().into_owned();
    let project = dispatch_create_project(requests, CreateProjectInput { root_path })
        .await?
        .project;
    for title in TICKETS {
        dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                project_id: project.id.clone(),
                title: title.to_owned(),
                provider: PROVIDER.to_owned(),
                creation_key: None,
            },
        )
        .await?;
    }
    Ok(())
}
