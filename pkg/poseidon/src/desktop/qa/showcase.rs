//! The `showcase` profile: real tickets driven by the scripted Showcase agent, for marketing screenshots.

use std::env::current_exe;
use std::path::Path;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{EnvVariable, McpServer, McpServerStdio};
use aves::bus::BusRpcContext;
use aves::config::{
    ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
    dispatch_save_config_section,
};
use corv::{AddProviderInput, AcpProvider, DiscussSettings, dispatch_add_provider};
use serde_json::json;

use hades::app::YachBackend;
use hades::gate::StageRunBasis;
use hades::tasks::{StageTaskSetup, TaskSchemaId, attach_stage_tasks};
use hades::ticket::{
    ApproveStageInput, ChildSource, CreateJustDoItInput, GetTicketInput, LaunchCurrentStageInput, ProjectId,
    SetBuildGrantInput, TicketId, dispatch_create_just_do_it, dispatch_get_ticket, dispatch_launch_current_stage,
};
use hades::utils::database::open_local_db;
use hades::utils::error::{QaError, YachError};
use hades::workshop::{
    BuildPayload, BuildStep, JUST_DO_IT_SET, LinkWorkInput, ListLinkedStageDefinitionsInput, ROOM_PAYLOAD_VERSION,
    SaveBuildInput, SetJustDoItProviderInput, dispatch_list_linked_stage_definitions, dispatch_save_build,
    dispatch_set_just_do_it_provider,
};
use aves::utils::database::{DatabaseError, connect_database};

use super::agent::{DONE_DIR_ENV, marker};

/// Provider name the Showcase agent registers under, in the slot a real harness would use.
pub(super) const PROVIDER: &str = "showcase";
const DISCUSS_SECTION: &str = "discuss";
const BUILD_NAME: &str = "test";
const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const TURN_POLL: Duration = Duration::from_millis(250);

/// A ticket the profile creates, the prompt that drives it, and whether it is approved so it lands.
struct ShowcaseTicket {
    title: &'static str,
    prompt: &'static str,
    /// Plans its work as dynamic tasks.
    tasks: bool,
    land: bool,
}

const TICKETS: [ShowcaseTicket; 7] = [
    ShowcaseTicket {
        title: "Make the test suite pass",
        prompt: "The test suite is red. Get it green.",
        tasks: false,
        land: false,
    },
    ShowcaseTicket {
        title: "Rewrite the README",
        prompt: "Rewrite the README so a new contributor can start in five minutes.",
        tasks: true,
        land: false,
    },
    ShowcaseTicket {
        title: "Move status updates to push",
        prompt: "Plan the move from polling to push notifications.",
        tasks: false,
        land: false,
    },
    ShowcaseTicket {
        title: "Review how this project works",
        prompt: "What should we change about how this project works?",
        tasks: false,
        land: false,
    },
    ShowcaseTicket {
        title: "Tidy the changelog",
        prompt: "Tidy the changelog for the next release.",
        tasks: false,
        land: true,
    },
    ShowcaseTicket {
        title: "Rename the config loader",
        prompt: "Rename the config loader to match the module.",
        tasks: false,
        land: true,
    },
    ShowcaseTicket {
        title: "Document the release checklist",
        prompt: "Document the release checklist.",
        tasks: false,
        land: true,
    },
];

/// Seeds the showcase after the `tasks` profile has created the project and its task schema.
pub(super) async fn seed(
    session: &str,
    data_dir: &Path,
    requests: &BusRpcContext,
    backend: &YachBackend,
    project: &ProjectId,
    schema_id: TaskSchemaId,
) -> Result<(), YachError> {
    let done = data_dir.join("showcase-done");
    register_provider(session, &done, requests).await?;
    dispatch_set_just_do_it_provider(
        requests,
        SetJustDoItProviderInput {
            provider: PROVIDER.to_owned(),
        },
    )
    .await?;
    grant_test_build(requests, backend, project).await?;
    for ticket in &TICKETS {
        let id = dispatch_create_just_do_it(
            requests,
            CreateJustDoItInput {
                chat: None,
                project_id: project.0.clone(),
                title: ticket.title.to_owned(),
                creation_key: Some(ticket.title.to_owned()),
                work_instruction: Some(ticket.prompt.to_owned()),
            },
        )
        .await?
        .ticket
        .id;
        if ticket.tasks {
            attach_dynamic_tasks(data_dir, project, &id, schema_id).await?;
        }
        dispatch_launch_current_stage(requests, LaunchCurrentStageInput { ticket_id: id.clone() }).await?;
        wait_for_turn(&done, ticket.prompt).await?;
        if ticket.land {
            approve(requests, backend, id).await?;
        }
    }
    Ok(())
}

/// Saves the Showcase agent as a configured provider and registers it with Discuss.
async fn register_provider(session: &str, done: &Path, requests: &BusRpcContext) -> Result<(), YachError> {
    let command = current_exe()?.to_string_lossy().into_owned();
    let server = McpServerStdio::new("Showcase", command)
        .args(vec!["qa".to_owned(), "--session".to_owned(), session.to_owned(), "agent".to_owned()])
        .env(vec![EnvVariable::new(DONE_DIR_ENV, done.to_string_lossy().into_owned())]);
    let provider = AcpProvider::from(McpServer::Stdio(server));
    let current = dispatch_get_config_section(
        requests,
        GetConfigSectionInput {
            section: DISCUSS_SECTION.to_owned(),
        },
    )
    .await?
    .value;
    let mut settings: DiscussSettings = serde_json::from_value(current).map_err(ConfigError::from)?;
    settings.agents.insert(PROVIDER.to_owned(), provider.clone());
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
                    command: "make test".to_owned(),
                    cwd: None,
                    timeout_secs: Some(120),
                }],
            },
        },
    )
    .await?;
    backend
        .workshop_sudo_service()
        .link_work(LinkWorkInput {
            work_item_id: saved.work_item_id,
            project_id: project.0.clone(),
            revision: saved.revision,
        })
        .await?;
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
async fn wait_for_turn(done: &Path, prompt: &str) -> Result<(), YachError> {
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
