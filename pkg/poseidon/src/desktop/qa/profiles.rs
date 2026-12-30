//! Named QA profiles: state a session starts from, seeded before its window opens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::{DatabaseError, connect_database};
use clap::ValueEnum;
use gix::object::tree::EntryKind;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::project::{CreateProjectInput, ListProjectsInput, dispatch_create_project, dispatch_list_projects};
use crate::tasks::{
    AddStageTaskInput, ListStageTasksInput, SaveTaskListInput, SaveTaskSchemaInput, SetTaskProgressInput,
    SetTaskSchemaCaptureFieldInput, StageTaskSetup, TaskEntryDependency, TaskEntryId, TaskError, TaskField,
    TaskFieldKind, TaskListEntry, TaskProgress, TaskSchemaId, attach_stage_tasks, dispatch_add_stage_task,
    dispatch_list_stage_tasks, dispatch_save_task_list, dispatch_save_task_schema, dispatch_set_task_progress,
};
use crate::ticket::{CreateJustDoItInput, ProjectId, dispatch_create_just_do_it};
use crate::user::{
    GetUserStateInput, GrantEverythingInput, UserState, dispatch_get_user_state, dispatch_grant_everything,
    write_qa_user,
};
use hades::app::YachBackend;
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
    /// Onboarding finished, a seeded QA project, and two unlaunched Just do it tickets.
    Onboarded,
    /// Onboarded with enough upcoming tickets to exercise the status strip overflow.
    DashboardStates,
    /// Onboarded with every Bill granted, so the Workshop and all its rooms are open.
    Everything,
    /// Everything, plus a seeded stage set, an open draft and two intents that gather items, for Workshop QA.
    Workshop,
    /// Everything, plus a task schema, a task list, and a Just do it ticket whose stage has dynamic tasks, for task QA.
    Tasks,
    /// Tasks, plus tickets the scripted Showcase agent works through, for the landing-page screenshots.
    Showcase,
    /// Showcase, plus the developer's own harnesses and every remaining surface seeded, for full capture runs.
    Full,
}

impl Profile {
    /// Seeds the selected profile before the window opens.
    pub(super) async fn seed(
        self,
        session: &str,
        data_dir: &Path,
        requests: &BusRpcContext,
        backend: &YachBackend,
    ) -> Result<(), YachError> {
        match self {
            Self::Showcase => {
                let (project, schema_id) = task_schema(data_dir, requests, backend, &[]).await?;
                super::showcase::seed(session, data_dir, requests, backend, &project, schema_id).await?;
                Ok(())
            }
            Self::Full => {
                let (project, schema_id) = task_schema(data_dir, requests, backend, &[]).await?;
                let seeding = super::showcase::seed(session, data_dir, requests, backend, &project, schema_id).await?;
                super::full::seed(session, &seeding).await
            }
            Self::Onboarded => onboarded(data_dir, requests, &TICKETS).await,
            Self::DashboardStates => dashboard_states(data_dir, requests).await,
            Self::Everything => everything(data_dir, requests, &TICKETS).await,
            Self::Tasks => tasks(data_dir, requests, backend).await,
            Self::Workshop => {
                everything(data_dir, requests, &TICKETS).await?;
                crate::workshop::write_qa_workshop(data_dir).await?;
                Ok(())
            }
        }
    }
}

/// Seeds everything, the Workshop and the session task schema; returns the QA project and the schema.
async fn task_schema(
    data_dir: &Path,
    requests: &BusRpcContext,
    backend: &YachBackend,
    tickets: &[&str],
) -> Result<(ProjectId, TaskSchemaId), YachError> {
    // Just do it tickets come from the built-in set, which needs a harness.
    crate::workshop::dispatch_set_just_do_it_provider(
        requests,
        crate::workshop::SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
    everything(data_dir, requests, tickets).await?;
    crate::workshop::write_qa_workshop(data_dir).await?;
    let root = qa_project_path(data_dir).canonicalize()?;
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
                "QA project for session directory not found",
            )
        })?;
    let project_id = ProjectId(project.id.clone());
    let schema_id = dispatch_save_task_schema(
        requests,
        SaveTaskSchemaInput {
            id: None,
            name: "Session subtask".to_owned(),
            fields: vec![
                TaskField {
                    name: "acceptance criteria".to_owned(),
                    kind: TaskFieldKind::Text,
                    required: true,
                },
                TaskField {
                    name: "suggested agent".to_owned(),
                    kind: TaskFieldKind::Agent,
                    required: false,
                },
                TaskField {
                    name: "files affected".to_owned(),
                    kind: TaskFieldKind::FileList,
                    required: false,
                },
            ],
        },
    )
    .await?
    .schema
    .id;
    backend
        .tasks_sudo_service()
        .set_task_schema_capture_field(SetTaskSchemaCaptureFieldInput {
            schema_id,
            field_name: Some("files affected".to_owned()),
        })
        .await?;
    Ok((project_id, schema_id))
}

async fn tasks(data_dir: &Path, requests: &BusRpcContext, backend: &YachBackend) -> Result<(), YachError> {
    let (project_id, schema_id) = task_schema(data_dir, requests, backend, &TICKETS).await?;
    let guide = TaskEntryId(Uuid::new_v4());
    let decisions = TaskEntryId(Uuid::new_v4());
    let links = TaskEntryId(Uuid::new_v4());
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
    .map(|(id, title, acceptance)| TaskListEntry {
        id,
        title: title.to_owned(),
        payload: task_payload(acceptance, &[], None),
    })
    .collect();
    dispatch_save_task_list(
        requests,
        SaveTaskListInput {
            id: None,
            name: "Documentation checklist".to_owned(),
            schema_id,
            entries,
            dependencies: vec![TaskEntryDependency {
                entry_id: links,
                depends_on: guide,
            }],
        },
    )
    .await?;
    let ticket_id = dispatch_create_just_do_it(
        requests,
        CreateJustDoItInput {
            chat: None,
            project_id: project_id.0.clone(),
            title: "PRD 1019: Task Management".to_owned(),
            creation_key: None,
            work_instruction: None,
        },
    )
    .await?
    .ticket
    .id;
    let database = open_local_db(data_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction()
        .await
        .map_err(DatabaseError::from)?;
    attach_stage_tasks(&tx, &ticket_id, 1, &StageTaskSetup::Dynamic { schema_id }).await?;
    tx.commit().await.map_err(DatabaseError::from)?;
    let plan_id = dispatch_list_stage_tasks(
        requests,
        ListStageTasksInput {
            ticket_id: ticket_id.clone(),
            stage_number: 1,
        },
    )
    .await?
    .tasks
    .plan
    .ok_or(TaskError::StageNotEnabled)?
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
        let task = dispatch_add_stage_task(
            requests,
            AddStageTaskInput {
                ticket_id: ticket_id.clone(),
                stage_number: 1,
                plan_id,
                title: title.to_owned(),
                payload: task_payload(acceptance, files, agent),
                depends_on: dependency.map(|index| vec![ids[index]]).unwrap_or_default(),
            },
        )
        .await?
        .task;
        ids.push(task.id);
    }
    for (task_id, progress) in ids.into_iter().zip([
        TaskProgress::Completed,
        TaskProgress::Claimed,
        TaskProgress::Submitted,
        TaskProgress::Approved,
    ]) {
        dispatch_set_task_progress(
            requests,
            SetTaskProgressInput {
                task_id,
                progress,
                superseded_by: None,
            },
        )
        .await?;
    }
    Ok(())
}

fn task_payload(acceptance: &str, files: &[&str], agent: Option<&str>) -> BTreeMap<String, Value> {
    let mut payload = BTreeMap::from([("acceptance criteria".to_owned(), json!(acceptance))]);
    if !files.is_empty() {
        payload.insert("files affected".to_owned(), json!(files));
    }
    if let Some(agent) = agent {
        payload.insert("suggested agent".to_owned(), json!(agent));
    }
    payload
}

async fn everything(data_dir: &Path, requests: &BusRpcContext, tickets: &[&str]) -> Result<(), YachError> {
    onboarded(data_dir, requests, tickets).await?;
    dispatch_grant_everything(
        requests,
        GrantEverythingInput {
            reason: "QA everything profile".to_owned(),
        },
    )
    .await?;
    Ok(())
}

async fn dashboard_states(data_dir: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    // Just do it tickets come from the built-in set, which needs a harness.
    crate::workshop::dispatch_set_just_do_it_provider(
        requests,
        crate::workshop::SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
    onboarded(data_dir, requests, &TICKETS).await?;
    let root = qa_project_path(data_dir).canonicalize()?;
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
                "QA project for session directory not found",
            )
        })?;
    for title in DASHBOARD_TICKETS {
        dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                chat: None,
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

async fn onboarded(data_dir: &Path, requests: &BusRpcContext, tickets: &[&str]) -> Result<(), YachError> {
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
    let root_path = seed_qa_project(data_dir)?.to_string_lossy().into_owned();
    let project = dispatch_create_project(requests, CreateProjectInput { root_path })
        .await?
        .project;
    for title in tickets {
        dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                chat: None,
                project_id: project.id.clone(),
                title: (*title).to_owned(),
                creation_key: None,
                work_instruction: None,
            },
        )
        .await?;
    }
    write_qa_user(data_dir, &user).await?;
    Ok(())
}

fn qa_project_path(data_dir: &Path) -> PathBuf {
    data_dir.join("yach")
}

/// The QA repository's commits, oldest first: (author, message).
const HISTORY: [(&str, &str); 12] = [
    ("Yach", "chore: initial import"),
    ("Ada", "feat(tickets): stage line for every ticket"),
    ("Yach", "feat(builds): await build results"),
    ("Ada", "fix(chat): keep tabs across restarts"),
    ("Ada", "feat(docs): documents as MCP resources"),
    ("Yach", "feat(vault): document and vault viewer"),
    ("Ada", "feat(permissions): reusable permission sets"),
    ("Yach", "feat(tasks): commit per task"),
    ("Ada", "chore(docs): tidy the release checklist"),
    ("Yach", "feat(mobile): pair a phone with your machine"),
    ("Ada", "fix(parser): accept seconds in durations"),
    ("Ada", "feat(reviews): structured review findings"),
];

/// Seed a standalone repository without invoking Git or using a real identity.
fn seed_qa_project(data_dir: &Path) -> Result<PathBuf, YachError> {
    let root = qa_project_path(data_dir);
    std::fs::create_dir(&root)?;
    let repo = gix::ThreadSafeRepository::init_opts(
        &root,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .map_err(|error| std::io::Error::other(error.to_string()))?
    .to_thread_local();
    let files = [
        (
            "docs/architecture/overview.md",
            "---\ntype: architecture\ntags: [reading, vault]\nsource: src/main.rs\ntopics: [projects, tickets, files, search]\n---\n# Architecture\n\nThe project brings its notes and source together.\n",
        ),
        (
            "docs/guides/reading.md",
            "---\ntype: guide\ntags: [reading, vault]\nsource: src/lib.rs\n---\n# Reading files\n\nBrowse the vault or open a source file.\n",
        ),
        (
            "docs/notes/planning.md",
            "---\ntype: note\ntags: [planning, project]\n---\n# Planning\n\nKeep the next steps close to the project.\n",
        ),
        ("src/main.rs", "fn main() {\n    println!(\"QA project\");\n}\n"),
        (
            "src/lib.rs",
            "pub fn greeting() -> &'static str {\n    \"Hello from QA\"\n}\n",
        ),
        ("config/project.toml", "[project]\nname = \"QA project\"\n"),
        // The showcase's `test` build fails on its first run and passes after.
        (
            "Makefile",
            "test:\n\t@echo 'running 42 tests'\n\t@if [ -f .tmp/first-run ]; then \\\n\t  echo 'test duration::parses_seconds ... ok'; echo 'test result: ok. 42 passed; 0 failed'; \\\n\telse mkdir -p .tmp && touch .tmp/first-run && \\\n\t  echo 'test duration::parses_seconds ... FAILED' && \\\n\t  echo \"  parse_duration(\\\"90s\\\"): unknown unit 's'\" && \\\n\t  echo 'test result: FAILED. 41 passed; 1 failed' && exit 1; fi\n",
        ),
    ];
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    for (path, content) in files {
        let destination = root.join(path);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(destination, content)?;
        let blob = repo
            .write_blob(content.as_bytes())
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .detach();
        tree.upsert(path, EntryKind::Blob, blob)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
    }
    let tree_id = tree
        .write()
        .map_err(|error| std::io::Error::other(error.to_string()))?
        .detach();
    // A short, realistic history, newest last, so the project's change map has something to show.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut parent: Option<gix::ObjectId> = None;
    for (index, (author, message)) in HISTORY.iter().enumerate() {
        let hours_ago = (HISTORY.len() - index) as u64 * 3;
        let time = format!("{} +0000", now.saturating_sub(hours_ago * 3600));
        let signature = gix::actor::SignatureRef {
            name: (*author).into(),
            email: "dev@example.invalid".into(),
            time: &time,
        };
        let id = repo
            .commit_as(signature, signature, "HEAD", *message, tree_id, parent)
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .detach();
        parent = Some(id);
    }
    repo.index_from_tree(&tree_id)
        .map_err(|error| std::io::Error::other(error.to_string()))?
        .write(Default::default(), Default::default())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(root)
}
