//! Named QA profiles: state a session starts from, seeded before its window opens.

use std::env::current_dir;
use std::path::Path;

use aves::bus::BusRpcContext;
use clap::ValueEnum;

use crate::project::{CreateProjectInput, ListProjectsInput, dispatch_create_project, dispatch_list_projects};
use crate::ticket::{CreateJustDoItInput, dispatch_create_just_do_it};
use crate::user::{GetUserStateInput, UserState, dispatch_get_user_state, write_qa_user};
use crate::utils::error::YachError;

/// Provider recorded for the profile user and its tickets; OpenCode is the initial harness.
const PROVIDER: &str = "opencode";
const TICKETS: [&str; 2] = ["Tidy the README", "Make the flaky test reliable"];
const DASHBOARD_TICKETS: [&str; 12] = [
    "Review the startup flow",
    "Polish the project selector",
    "Inspect the delivery status",
    "Improve keyboard navigation",
    "Check the release notes",
    "Review the project settings",
    "Tidy the command palette",
    "Explore the ticket view",
    "Check the workspace layout",
    "Review the activity summary",
    "Inspect the machine status",
    "Polish the dashboard controls",
];

/// A starting state for a QA session.
#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Profile {
    /// Onboarding finished, this repository as a project, and two unlaunched Just do it tickets.
    Onboarded,
    /// Onboarded with enough upcoming tickets to exercise the status strip overflow.
    DashboardStates,
}

impl Profile {
    /// Seeds the selected profile before the window opens.
    pub(super) async fn seed(self, config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
        match self {
            Self::Onboarded => onboarded(config_dir, requests).await,
            Self::DashboardStates => dashboard_states(config_dir, requests).await,
        }
    }
}

async fn dashboard_states(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    onboarded(config_dir, requests).await?;
    let root = current_dir()?.canonicalize()?;
    let projects = dispatch_list_projects(requests, ListProjectsInput {})
        .await?
        .projects;
    let project = projects
        .iter()
        .find(|project| {
            project
                .local_binding
                .as_ref()
                .and_then(|binding| binding.root.as_ref())
                .is_some_and(|path| path.canonicalize().is_ok_and(|path| path == root))
        })
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "QA project for current directory not found",
            )
        })?;
    for title in DASHBOARD_TICKETS {
        dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                project_id: project.id.clone(),
                title: title.to_owned(),
                provider: PROVIDER.to_owned(),
                creation_key: Some(title.to_owned()),
                work_instruction: None,
            },
        )
        .await?;
    }
    Ok(())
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
                work_instruction: None,
            },
        )
        .await?;
    }
    Ok(())
}
