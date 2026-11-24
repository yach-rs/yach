//! Named QA profiles: state a session starts from, seeded before its window opens.

use std::collections::BTreeMap;
use std::env::current_dir;
use std::path::Path;

use aves::bus::BusRpcContext;
use aves::utils::database::{DatabaseError, connect_database};
use clap::ValueEnum;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::project::{CreateProjectInput, ListProjectsInput, dispatch_create_project, dispatch_list_projects};
use crate::ticket::{CreateJustDoItInput, ProjectId, dispatch_create_just_do_it};
use crate::todo::{
    AddStageTodoInput, ListStageTodosInput, SaveTodoListInput, SaveTodoSchemaInput, SetTodoProgressInput,
    SetTodoSchemaAttachmentsInput, StageTodoSetup, TodoEntryDependency, TodoEntryId, TodoError, TodoField,
    TodoFieldKind, TodoListEntry, TodoProgress, attach_stage_todos, dispatch_add_stage_todo, dispatch_list_stage_todos,
    dispatch_save_todo_list, dispatch_save_todo_schema, dispatch_set_todo_progress,
    dispatch_set_todo_schema_attachments,
};
use crate::user::{
    GetUserStateInput, GrantEverythingInput, UserState, dispatch_get_user_state, dispatch_grant_everything,
    write_qa_user,
};
use hades::utils::database::open_local_db;
use hades::utils::error::YachError;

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
    /// Onboarded with every Bill granted, so the Workshop and all its rooms are open.
    Everything,
    /// Everything, plus a seeded stage set, an open draft and two intents that gather items, for Workshop QA.
    Workshop,
    /// Everything, plus a todo schema, a todo list, and a Just do it ticket whose stage has dynamic todos, for todo QA.
    Todos,
}

impl Profile {
    /// Seeds the selected profile before the window opens.
    pub(super) async fn seed(self, config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
        match self {
            Self::Onboarded => onboarded(config_dir, requests).await,
            Self::DashboardStates => dashboard_states(config_dir, requests).await,
            Self::Everything => everything(config_dir, requests).await,
            Self::Todos => todos(config_dir, requests).await,
            Self::Workshop => {
                everything(config_dir, requests).await?;
                crate::workshop::write_qa_workshop(config_dir).await?;
                Ok(())
            }
        }
    }
}

async fn todos(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    // Just do it tickets come from the built-in set, which needs a harness.
    crate::workshop::dispatch_set_just_do_it_provider(
        requests,
        crate::workshop::SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
    everything(config_dir, requests).await?;
    crate::workshop::write_qa_workshop(config_dir).await?;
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
    let project_id = ProjectId(project.id.clone());
    let schema_id = dispatch_save_todo_schema(
        requests,
        SaveTodoSchemaInput {
            id: None,
            name: "Session subtask".to_owned(),
            fields: vec![
                TodoField {
                    name: "acceptance criteria".to_owned(),
                    kind: TodoFieldKind::Text,
                    required: true,
                },
                TodoField {
                    name: "suggested agent".to_owned(),
                    kind: TodoFieldKind::Agent,
                    required: false,
                },
                TodoField {
                    name: "files affected".to_owned(),
                    kind: TodoFieldKind::FileList,
                    required: false,
                },
            ],
        },
    )
    .await?
    .schema
    .id;
    dispatch_set_todo_schema_attachments(
        requests,
        SetTodoSchemaAttachmentsInput {
            schema_id,
            project_ids: vec![project_id.clone()],
        },
    )
    .await?;
    let guide = TodoEntryId(Uuid::new_v4());
    let decisions = TodoEntryId(Uuid::new_v4());
    let links = TodoEntryId(Uuid::new_v4());
    let entries = [
        (guide, "Update the user guide", "Guide matches shipped behavior."),
        (
            decisions,
            "Record implementation decisions",
            "Decisions are written down.",
        ),
        (links, "Check documentation links", "No broken links."),
    ]
    .into_iter()
    .map(|(id, title, acceptance)| TodoListEntry {
        id,
        title: title.to_owned(),
        payload: todo_payload(acceptance, &[], None),
    })
    .collect();
    dispatch_save_todo_list(
        requests,
        SaveTodoListInput {
            id: None,
            name: "Documentation checklist".to_owned(),
            schema_id,
            entries,
            dependencies: vec![TodoEntryDependency {
                entry_id: links,
                depends_on: guide,
            }],
        },
    )
    .await?;
    let ticket_id = dispatch_create_just_do_it(
        requests,
        CreateJustDoItInput {
            project_id: project.id.clone(),
            title: "PRD 1019: Todo Management".to_owned(),
            creation_key: None,
            work_instruction: None,
        },
    )
    .await?
    .ticket
    .id;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction()
        .await
        .map_err(DatabaseError::from)?;
    attach_stage_todos(&tx, &project_id, &ticket_id, 1, &StageTodoSetup::Dynamic { schema_id }).await?;
    tx.commit().await.map_err(DatabaseError::from)?;
    let plan_id = dispatch_list_stage_todos(
        requests,
        ListStageTodosInput {
            ticket_id: ticket_id.clone(),
            stage_number: 1,
        },
    )
    .await?
    .todos
    .plan
    .ok_or(TodoError::StageNotEnabled)?
    .plan_id;
    let mut ids = Vec::new();
    for (title, acceptance, files, agent, dependency) in [
        (
            "Audit the README",
            "README sections reviewed.",
            &["README.md"][..],
            None,
            None,
        ),
        (
            "Rewrite the Install section",
            "Commands run on a clean checkout.",
            &["README.md", "Makefile"][..],
            None,
            Some(0),
        ),
        ("Document usage", "Usage examples compile.", &[][..], None, Some(0)),
        ("Check links", "No broken links.", &[][..], None, None),
        (
            "Add a quick start",
            "Quick start under ten steps.",
            &[][..],
            Some("Writer"),
            Some(1),
        ),
    ] {
        let todo = dispatch_add_stage_todo(
            requests,
            AddStageTodoInput {
                ticket_id: ticket_id.clone(),
                stage_number: 1,
                plan_id,
                title: title.to_owned(),
                payload: todo_payload(acceptance, files, agent),
                depends_on: dependency.map(|index| vec![ids[index]]).unwrap_or_default(),
            },
        )
        .await?
        .todo;
        ids.push(todo.id);
    }
    for (todo_id, progress) in ids.into_iter().zip([
        TodoProgress::Completed,
        TodoProgress::Claimed,
        TodoProgress::Submitted,
        TodoProgress::Approved,
    ]) {
        dispatch_set_todo_progress(requests, SetTodoProgressInput { todo_id, progress }).await?;
    }
    Ok(())
}

fn todo_payload(acceptance: &str, files: &[&str], agent: Option<&str>) -> BTreeMap<String, Value> {
    let mut payload = BTreeMap::from([("acceptance criteria".to_owned(), json!(acceptance))]);
    if !files.is_empty() {
        payload.insert("files affected".to_owned(), json!(files));
    }
    if let Some(agent) = agent {
        payload.insert("suggested agent".to_owned(), json!(agent));
    }
    payload
}

async fn everything(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    onboarded(config_dir, requests).await?;
    dispatch_grant_everything(
        requests,
        GrantEverythingInput {
            reason: "QA everything profile".to_owned(),
        },
    )
    .await?;
    Ok(())
}

async fn dashboard_states(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    // Just do it tickets come from the built-in set, which needs a harness.
    crate::workshop::dispatch_set_just_do_it_provider(
        requests,
        crate::workshop::SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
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
                creation_key: Some(title.to_owned()),
                work_instruction: None,
            },
        )
        .await?;
    }
    Ok(())
}

async fn onboarded(config_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    // Just do it tickets come from the built-in set, which needs a harness.
    crate::workshop::dispatch_set_just_do_it_provider(
        requests,
        crate::workshop::SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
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
                creation_key: None,
                work_instruction: None,
            },
        )
        .await?;
    }
    Ok(())
}
