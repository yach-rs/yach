//! The `showcase` profile: real tickets driven by the scripted Showcase agent, for marketing screenshots.

use std::env::current_exe;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{EnvVariable, McpServer, McpServerStdio};
use aves::bus::BusRpcContext;
use aves::config::{
    ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
    dispatch_save_config_section,
};
use corv::{
    AcpProvider, AddProviderInput, DiscussSettings, InstallTeamInput, SendUserTurnInput, dispatch_add_provider,
    dispatch_install_team,
};
use serde_json::json;

use aves::utils::database::{DatabaseError, connect_database};
use hades::app::YachBackend;
use hades::documents::{SaveWorkbookSchemaInput, StageWorkbook, WorkbookEntry, dispatch_save_workbook_schema};
use hades::gate::GatePolicySelection;
use hades::gate::StageRunBasis;
use hades::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, SetProjectLogoInput, SonyaScope, dispatch_ensure_sonya_scope_session,
};
use hades::tasks::{StageTaskSetup, TaskSchemaId, attach_stage_tasks};
use hades::ticket::{
    ApproveStageInput, CapabilitySubject, ChildSource, CreateJustDoItInput, CreateTicketInput, GetTicketInput,
    InteractiveConfig, LaunchCurrentStageInput, NewChatChoice, NewChatLaunch, ProjectId, SequenceDefinition,
    SetBuildGrantInput, StageWorkspace, TicketId, dispatch_create_just_do_it, dispatch_create_ticket,
    dispatch_get_ticket, dispatch_launch_current_stage, interactive_child,
};
use hades::user::SetLocalAvatarInput;
use hades::utils::database::open_local_db;
use hades::utils::error::{QaError, YachError};
use hades::workshop::{
    BuildPayload, BuildStep, JUST_DO_IT_SET, LinkWorkInput, ListLinkedStageDefinitionsInput, ListWorkshopWorkInput,
    ROOM_PAYLOAD_VERSION, SaveBuildInput, SaveStageSetInput, SetJustDoItProviderInput, SetPayload, StagePayload,
    StageStep, dispatch_list_linked_stage_definitions, dispatch_list_workshop_work, dispatch_save_build,
    dispatch_save_stage_set, dispatch_set_just_do_it_provider,
};

use super::agent::{DONE_DIR_ENV, marker};

/// Provider name the Showcase agent registers under, in the slot a real harness would use.
pub(super) const PROVIDER: &str = "showcase";
const DISCUSS_SECTION: &str = "discuss";
/// The built-in Team whose leader runs each showcase ticket session.
pub(super) const TEAM: &str = "chief-of-staff";
const BUILD_NAME: &str = "test";
const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const TURN_POLL: Duration = Duration::from_millis(250);

/// Which phase set a ticket runs, and how many of its stages are approved during seeding.
#[derive(Clone, Copy)]
pub(super) enum Phases {
    JustDoIt { approve: u32 },
    Formal { approve: u32 },
}

/// A ticket the profile creates, the prompt that drives its first turn, and how far it advances.
pub(super) struct ShowcaseTicket {
    pub(super) title: &'static str,
    pub(super) prompt: &'static str,
    /// Sent once the first turn ends, when the stage is recorded and the agent may call phase tools.
    pub(super) follow_up: Option<&'static str>,
    /// Plans its work as dynamic tasks.
    pub(super) tasks: bool,
    pub(super) phases: Phases,
}

/// What seeding one ticket needs: the session's stores, the QA project and the formal phase set.
pub(super) struct Seeding<'a> {
    pub(super) data_dir: &'a Path,
    pub(super) requests: &'a BusRpcContext,
    pub(super) backend: &'a YachBackend,
    pub(super) project: &'a ProjectId,
    pub(super) schema_id: TaskSchemaId,
    pub(super) formal: Vec<SequenceDefinition>,
}

impl Seeding<'_> {
    /// Where the Showcase agent marks its finished turns.
    pub(super) fn done(&self) -> PathBuf {
        self.data_dir.join("showcase-done")
    }
}

const fn ticket(title: &'static str, prompt: &'static str, phases: Phases) -> ShowcaseTicket {
    ShowcaseTicket {
        title,
        prompt,
        follow_up: None,
        tasks: false,
        phases,
    }
}

/// Seeded in this order; the dashboard lists newest first, so landed work ends up at the bottom.
const TICKETS: [ShowcaseTicket; 10] = [
    ticket(
        "1031: Docs as MCP Resources",
        "Expose the project docs as MCP resources.",
        Phases::Formal { approve: 4 },
    ),
    ticket(
        "1035: Document and Vault Viewer",
        "Build one viewer for documents and vaults.",
        Phases::Formal { approve: 4 },
    ),
    ticket(
        "1036: Permission Sets",
        "Add reusable permission sets for agents.",
        Phases::Formal { approve: 4 },
    ),
    ticket(
        "1037: Task Commits",
        "Commit once per finished task.",
        Phases::Formal { approve: 2 },
    ),
    ShowcaseTicket {
        title: "1042: Push Status Updates",
        prompt: "Plan the move from polling to push notifications.",
        follow_up: Some("Write it up on the ticket."),
        tasks: false,
        phases: Phases::Formal { approve: 0 },
    },
    ticket(
        "1041: Improve Archives",
        "Make ticket archives searchable.",
        Phases::Formal { approve: 1 },
    ),
    ticket(
        "Review how this project works",
        "What should we change about how this project works?",
        Phases::JustDoIt { approve: 0 },
    ),
    ShowcaseTicket {
        title: "Rewrite the README",
        prompt: "Rewrite the README so a new contributor can start in five minutes.",
        follow_up: Some("Go ahead and plan it out."),
        tasks: true,
        phases: Phases::JustDoIt { approve: 0 },
    },
    ShowcaseTicket {
        title: "Fix duration parsing",
        prompt: "The test suite is red. Get it green.",
        follow_up: Some("Go ahead and run the tests."),
        tasks: false,
        phases: Phases::JustDoIt { approve: 0 },
    },
    ticket(
        "1044: Improve Onboarding",
        "Shorten the first five minutes.",
        Phases::Formal { approve: 1 },
    ),
];

/// The formal phase set's stages, in order: (name, workbook entries written, workbook entries read).
const FORMAL_STAGES: [(&str, &[&str], &[&str]); 4] = [
    ("Explore", &["plan", "decision"], &[]),
    ("Plan", &["plan"], &["decision"]),
    ("Code+Review", &[], &["plan", "decision"]),
    ("Land", &[], &["plan"]),
];
const FORMAL_SET: &str = "Formal Delivery";
/// The profile picture shown in the app row.
const AVATAR: &[u8] = include_bytes!("showcase/avatar.jpg");
/// The project's logo, the Yach mark.
const LOGO: &[u8] = include_bytes!("../../../../../docs/design/shipped/brand/yach_dark_tile.png");
const STAGE_TIMEOUT: Duration = Duration::from_secs(60);

/// Seeds the showcase after the `tasks` profile has created the project and its task schema.
pub(super) async fn seed<'a>(
    session: &str,
    data_dir: &'a Path,
    requests: &'a BusRpcContext,
    backend: &'a YachBackend,
    project: &'a ProjectId,
    schema_id: TaskSchemaId,
) -> Result<Seeding<'a>, YachError> {
    let done = data_dir.join("showcase-done");
    register_provider(session, &done, requests).await?;
    dispatch_set_just_do_it_provider(
        requests,
        SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
    let avatar = data_dir.join("avatar.jpg");
    std::fs::write(&avatar, AVATAR)?;
    backend
        .user_sudo_service()
        .set_local_avatar(SetLocalAvatarInput { path: avatar })
        .await?;
    let logo = data_dir.join("logo.png");
    std::fs::write(&logo, LOGO)?;
    backend
        .project_sudo_service()
        .set_project_logo(SetProjectLogoInput {
            project_id: project.0.clone(),
            logo_path: Some(logo),
        })
        .await?;
    // Pins the app conversation, and with it the Workshop researchers, to the Showcase agent.
    dispatch_ensure_sonya_scope_session(
        requests,
        EnsureSonyaScopeSessionInput {
            scope: SonyaScope::Application,
            mode: EnsureMode::Reserve,
            provider: PROVIDER.to_owned(),
            tooling: Default::default(),
        },
    )
    .await?;
    grant_test_build(requests, backend, project).await?;
    let seeding = Seeding {
        data_dir,
        requests,
        backend,
        project,
        schema_id,
        formal: formal_entries(requests, project).await?,
    };
    for ticket in &TICKETS {
        run_ticket(&seeding, ticket).await?;
    }
    Ok(seeding)
}

/// Creates one ticket, plays its scripted turns and approves its stages; returns the ticket.
pub(super) async fn run_ticket(seeding: &Seeding<'_>, ticket: &ShowcaseTicket) -> Result<TicketId, YachError> {
    let Seeding {
        data_dir,
        requests,
        backend,
        project,
        schema_id,
        formal,
    } = seeding;
    let done = seeding.done();
    {
        let (id, approvals) = match ticket.phases {
            Phases::JustDoIt { approve } => {
                let id = dispatch_create_just_do_it(
                    requests,
                    CreateJustDoItInput {
                        chat: Some(NewChatLaunch {
                            provider: PROVIDER.to_owned(),
                            choice: NewChatChoice::Team(TEAM.to_owned()),
                        }),
                        project_id: project.0.clone(),
                        title: ticket.title.to_owned(),
                        creation_key: Some(ticket.title.to_owned()),
                        work_instruction: Some(ticket.prompt.to_owned()),
                    },
                )
                .await?
                .ticket
                .id;
                (id, approve)
            }
            Phases::Formal { approve } => {
                let id = dispatch_create_ticket(
                    requests,
                    CreateTicketInput {
                        project_id: project.0.clone(),
                        title: ticket.title.to_owned(),
                        entries: formal.clone(),
                        creation_key: Some(ticket.title.to_owned()),
                        work_instruction: Some(ticket.prompt.to_owned()),
                    },
                )
                .await?
                .ticket
                .id;
                (id, approve)
            }
        };
        if ticket.tasks {
            attach_dynamic_tasks(data_dir, project, &id, *schema_id).await?;
        }
        dispatch_launch_current_stage(requests, LaunchCurrentStageInput { ticket_id: id.clone() }).await?;
        wait_for_turn(&done, ticket.prompt).await?;
        if let Some(follow_up) = ticket.follow_up {
            follow(requests, backend, id.clone(), follow_up).await?;
            wait_for_turn(&done, follow_up).await?;
        }
        for stage in 1..=approvals {
            wait_for_stage(requests, &id, stage).await?;
            approve(requests, backend, id.clone()).await?;
        }
        Ok(id)
    }
}

/// Saves the four-phase set with a ticket workbook, links it to the project and returns its ticket entries.
async fn formal_entries(requests: &BusRpcContext, project: &ProjectId) -> Result<Vec<SequenceDefinition>, YachError> {
    let workbook = dispatch_save_workbook_schema(
        requests,
        SaveWorkbookSchemaInput {
            id: None,
            name: "Delivery workbook".to_owned(),
            entries: [
                ("plan", "How the change will be made."),
                ("decision", "A choice and the reasons behind it."),
            ]
            .into_iter()
            .map(|(kind, description)| WorkbookEntry {
                kind: kind.to_owned(),
                enabled: true,
                description: description.to_owned(),
                repeats: true,
                marked: false,
            })
            .collect(),
            has_gallery: None,
        },
    )
    .await?
    .schema
    .id;
    let config = InteractiveConfig {
        provider: PROVIDER.to_owned(),
        subject: Some(CapabilitySubject::Team(TEAM.to_owned())),
        tooling: Default::default(),
        response_id: None,
        new_chat: None,
    };
    let mut stages = Vec::new();
    for (name, write, read) in FORMAL_STAGES {
        stages.push(StageStep {
            name: Some(name.to_owned()),
            child: interactive_child(name, &config)?,
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workspace: StageWorkspace::User,
            workbook: Some(StageWorkbook {
                schema_id: workbook,
                write: write.iter().map(|kind| (*kind).to_owned()).collect(),
                read: read.iter().map(|kind| (*kind).to_owned()).collect(),
            }),
            global_workbooks: Vec::new(),
            review_schema_id: None,
            merge_back: None,
            commit_preparation: None,
        });
    }
    let saved = dispatch_save_stage_set(
        requests,
        SaveStageSetInput {
            draft_id: None,
            work_item_id: None,
            payload: SetPayload::Stages(StagePayload {
                payload_version: ROOM_PAYLOAD_VERSION,
                name: FORMAL_SET.to_owned(),
                stages,
                publication: None,
            }),
            project_id: Some(project.0.clone()),
        },
    )
    .await?;
    let set = dispatch_list_linked_stage_definitions(
        requests,
        ListLinkedStageDefinitionsInput {
            project_id: project.0.clone(),
        },
    )
    .await?
    .sets
    .into_iter()
    .find(|set| set.work_item_id == saved.work_item_id.to_string())
    .ok_or_else(|| QaError::Session("the formal phase set is not linked to the QA project".to_owned()))?;
    Ok(set
        .stages
        .into_iter()
        .map(|stage| SequenceDefinition::Stage { stage: Box::new(stage) })
        .chain(set.publication)
        .collect())
}

/// Waits until `stage` is the ticket's current stage and its run has started.
async fn wait_for_stage(requests: &BusRpcContext, ticket_id: &TicketId, stage: u32) -> Result<(), YachError> {
    let deadline = Instant::now() + STAGE_TIMEOUT;
    loop {
        let ticket = dispatch_get_ticket(
            requests,
            GetTicketInput {
                ticket_id: ticket_id.clone(),
            },
        )
        .await?
        .ticket;
        let running = ticket.current_stage == stage
            && ticket
                .entries
                .iter()
                .any(|entry| entry.stage_number == stage && entry.execution_id.is_some());
        if running {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(QaError::Session(format!("{} did not reach stage {stage}", ticket.title)).into());
        }
        tokio::time::sleep(TURN_POLL).await;
    }
}

/// Saves the Showcase agent as a configured provider and registers it with Discuss.
async fn register_provider(session: &str, done: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    let command = current_exe()?.to_string_lossy().into_owned();
    let server = McpServerStdio::new("Showcase", command)
        .args(vec![
            "qa".to_owned(),
            "--session".to_owned(),
            session.to_owned(),
            "agent".to_owned(),
        ])
        .env(vec![EnvVariable::new(
            DONE_DIR_ENV,
            done.to_string_lossy().into_owned(),
        )]);
    // The agent's tool steps need Yach's MCP servers, which Corv passes only to application-MCP providers.
    let mut spec = serde_json::to_value(AcpProvider::from(McpServer::Stdio(server))).map_err(ConfigError::from)?;
    spec["application_mcp_enabled"] = json!(true);
    let provider: AcpProvider = serde_json::from_value(spec).map_err(ConfigError::from)?;
    let current = dispatch_get_config_section(
        requests,
        GetConfigSectionInput {
            section: DISCUSS_SECTION.to_owned(),
        },
    )
    .await?
    .value;
    let mut settings: DiscussSettings = serde_json::from_value(current).map_err(ConfigError::from)?;
    settings
        .agents
        .insert(PROVIDER.to_owned(), provider.clone());
    dispatch_save_config_section(
        requests,
        SaveConfigSectionInput {
            section: DISCUSS_SECTION.to_owned(),
            value: json!({ "agents": serde_json::to_value(&settings.agents).map_err(ConfigError::from)? }),
        },
    )
    .await?;
    dispatch_add_provider(
        requests,
        AddProviderInput {
            provider_name: PROVIDER.to_owned(),
            provider_spec: provider,
        },
    )
    .await?;
    // Sessions are attributed to their agent; a Team gives each ticket session a named agent, as in the app.
    dispatch_install_team(
        requests,
        InstallTeamInput {
            leader_id: TEAM.to_owned(),
            provider_name: PROVIDER.to_owned(),
            member_overrides: Default::default(),
            theme_color: None,
            root: None,
            project_id: None,
        },
    )
    .await?;
    Ok(())
}

/// Saves the `test` build, links it to the project and grants it to the Just do it phase.
async fn grant_test_build(
    requests: &BusRpcContext,
    backend: &YachBackend,
    project: &ProjectId,
) -> Result<(), YachError> {
    let saved = dispatch_save_build(
        requests,
        SaveBuildInput {
            work_item_id: None,
            payload: BuildPayload {
                payload_version: ROOM_PAYLOAD_VERSION,
                name: BUILD_NAME.to_owned(),
                steps: vec![BuildStep {
                    interpreter: "sh".to_owned(),
                    command: "make --no-print-directory test".to_owned(),
                    cwd: None,
                    timeout_secs: Some(120),
                }],
            },
        },
    )
    .await?;
    // A phase grant applies only while its set is linked; the built-in Just do it set starts unlinked.
    let just_do_it = dispatch_list_workshop_work(requests, ListWorkshopWorkInput { room: None })
        .await?
        .items
        .into_iter()
        .find(|item| item.id == JUST_DO_IT_SET.to_string())
        .ok_or_else(|| QaError::Session("the Just do it set was not created".to_owned()))?;
    let workshop = backend.workshop_sudo_service();
    for (work_item_id, revision) in [
        (JUST_DO_IT_SET, just_do_it.current_revision),
        (saved.work_item_id, saved.revision),
    ] {
        workshop
            .link_work(LinkWorkInput {
                work_item_id,
                project_id: project.0.clone(),
                revision,
            })
            .await?;
    }
    let sets = dispatch_list_linked_stage_definitions(
        requests,
        ListLinkedStageDefinitionsInput {
            project_id: project.0.clone(),
        },
    )
    .await?
    .sets;
    let phase = sets
        .iter()
        .find(|set| set.work_item_id == JUST_DO_IT_SET.to_string())
        .and_then(|set| set.stages.first())
        .and_then(|stage| match &stage.child {
            ChildSource::Pinned { definition, .. } => Some(definition.flow_id),
            _ => None,
        })
        .ok_or_else(|| QaError::Session("the Just do it phase is not linked to the QA project".to_owned()))?;
    backend
        .ticket_sudo_service()
        .set_build_grant(SetBuildGrantInput {
            project_id: project.0.clone(),
            set_work_item_id: JUST_DO_IT_SET,
            phase_flow_id: phase,
            build_id: saved.work_item_id,
        })
        .await?;
    Ok(())
}

async fn attach_dynamic_tasks(
    data_dir: &Path,
    project: &ProjectId,
    ticket: &TicketId,
    schema_id: TaskSchemaId,
) -> Result<(), YachError> {
    let database = open_local_db(data_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction()
        .await
        .map_err(DatabaseError::from)?;
    attach_stage_tasks(&tx, project, ticket, 1, &StageTaskSetup::Dynamic { schema_id }).await?;
    tx.commit().await.map_err(DatabaseError::from)?;
    Ok(())
}

/// Waits until the Showcase agent marks the turn for `prompt` as finished.
pub(super) async fn wait_for_turn(done: &Path, prompt: &str) -> Result<(), YachError> {
    let path = done.join(marker(prompt));
    let deadline = Instant::now() + TURN_TIMEOUT;
    while !path.exists() {
        if Instant::now() >= deadline {
            return Err(QaError::Session(format!("the Showcase agent did not finish: {prompt}")).into());
        }
        tokio::time::sleep(TURN_POLL).await;
    }
    Ok(())
}

/// Sends `text` as the user's next turn in the ticket's current stage session.
async fn follow(
    requests: &BusRpcContext,
    backend: &YachBackend,
    ticket_id: TicketId,
    text: &str,
) -> Result<(), YachError> {
    let ticket = dispatch_get_ticket(requests, GetTicketInput { ticket_id })
        .await?
        .ticket;
    let session = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .and_then(|entry| entry.session_id)
        .ok_or_else(|| QaError::Session(format!("{} has no stage session", ticket.title)))?;
    backend
        .discuss_streaming_service()
        .send_user_turn(SendUserTurnInput {
            discuss_session_id: session,
            text: text.to_owned(),
            images: Vec::new(),
            resource_links: Vec::new(),
            audio: Vec::new(),
        })
        .await?;
    Ok(())
}

/// Approves the ticket's current stage as the user, so its work lands.
async fn approve(requests: &BusRpcContext, backend: &YachBackend, ticket_id: TicketId) -> Result<(), YachError> {
    let ticket = dispatch_get_ticket(
        requests,
        GetTicketInput {
            ticket_id: ticket_id.clone(),
        },
    )
    .await?
    .ticket;
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .and_then(|entry| Some((entry.stage_number, entry.child_flow_id?, entry.execution_id?)))
        .ok_or_else(|| QaError::Session(format!("{} has no running stage to approve", ticket.title)))?;
    let (stage_number, flow_id, execution_id) = entry;
    backend
        .ticket_sudo_service()
        .approve_stage(ApproveStageInput {
            ticket_id,
            stage_number,
            run: StageRunBasis::Execution { flow_id, execution_id },
            destination_override: None,
            prepared_message_edit: None,
        })
        .await?;
    Ok(())
}
