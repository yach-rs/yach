use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::{
    DiscussError, DiscussSessionId, DiscussSessionSetup, InstallTeamAndStartSessionInput, LoadSessionInput,
    SessionLaunchConfig, dispatch_install_team_and_start_session, dispatch_load_session,
};
use tokio::sync::Mutex;
use turso::transaction::TransactionBehavior;

use crate::application_ui::labels::{first_touch as labels, session_names};
use crate::ticket::{
    CapabilityStore, CapabilitySubject, CreateJustDoItInput, EntryStatus, LaunchCurrentStageInput, ProjectId, TicketId,
    compose_project_chat_tooling, dispatch_create_just_do_it, dispatch_launch_current_stage,
};
use crate::utils::{database::open_local_db, error::YachError};

use super::{GET_PROJECT_SQL, ProjectError, ensure_sonya_project};

const RESERVE_SESSION: &str = include_str!("queries/reserve_sonya_session.sql");
const GET_SESSION: &str = include_str!("queries/get_sonya_session.sql");
const GET_PROJECT_PROVIDER: &str = include_str!("queries/get_sonya_provider.sql");
const LIST_PROJECT_SESSIONS: &str = include_str!("queries/list_sonya_project_sessions.sql");
const LEADER: &str = "chief-of-staff";
/// Corv's validation message for providers without configured launches; a machine identity, not display text.
const UNSUPPORTED_LAUNCH_CONFIG: &str = "Provider does not support session launch configuration";

// Prevent a second caller starting the same reserved id before Discuss persists it.
static START_LOCK: Mutex<()> = Mutex::const_new(());
static NUDGE_LOCK: Mutex<()> = Mutex::const_new(());

/// Ensure independent onboarding tickets, starting only Welcome.
pub(crate) async fn bootstrap_nudges(
    config_dir: &Path,
    context: &BusRpcContext,
    provider: &str,
) -> Result<Vec<TicketId>, YachError> {
    let _guard = NUDGE_LOCK.lock().await;
    let project = ensure_sonya_project(config_dir).await?;
    let nudges = [
        ("onboarding.welcome", labels::NUDGE_WELCOME),
        ("onboarding.shape", labels::NUDGE_SHAPE),
        ("onboarding.connect", labels::NUDGE_CONNECT),
        ("onboarding.recall", labels::NUDGE_RECALL),
        ("onboarding.turn_everything_on", labels::NUDGE_EVERYTHING),
    ];
    let mut tickets = Vec::with_capacity(nudges.len());
    let mut welcome = None;
    for (key, title) in nudges {
        let ticket = dispatch_create_just_do_it(
            context,
            CreateJustDoItInput {
                project_id: project.id.clone(),
                title: title.to_owned(),
                provider: provider.to_owned(),
                creation_key: Some(key.to_owned()),
            },
        )
        .await?
        .ticket;
        if key == "onboarding.welcome"
            && ticket
                .entries
                .first()
                .is_some_and(|entry| entry.status == EntryStatus::Upcoming)
        {
            welcome = Some(ticket.id.clone());
        }
        tickets.push(ticket.id);
    }
    if let Some(ticket_id) = welcome {
        dispatch_launch_current_stage(context, LaunchCurrentStageInput { ticket_id }).await?;
    }
    Ok(tickets)
}

/// Ensure the onboarding session in Sonya's own project.
pub(crate) async fn ensure_welcome_session(
    config_dir: &Path,
    context: &BusRpcContext,
    provider: &str,
    tooling: &SessionLaunchConfig,
) -> Result<DiscussSessionId, YachError> {
    let project = ensure_sonya_project(config_dir).await?;
    ensure_session(config_dir, context, &project.id, provider, "welcome", tooling).await
}

/// Ensure a project's own Sonya session, distinct from the welcome session.
pub(crate) async fn ensure_project_sonya_session(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    provider: &str,
    tooling: &SessionLaunchConfig,
) -> Result<DiscussSessionId, YachError> {
    ensure_session(config_dir, context, project_id, provider, "project", tooling).await
}

async fn ensure_session(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    provider: &str,
    purpose: &str,
    tooling: &SessionLaunchConfig,
) -> Result<DiscussSessionId, YachError> {
    let _guard = START_LOCK.lock().await;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await
        .map_err(ProjectError::from)?;
    let mut projects = tx
        .query(GET_PROJECT_SQL, (project_id,))
        .await
        .map_err(ProjectError::from)?;
    let row = projects
        .next()
        .await
        .map_err(ProjectError::from)?
        .ok_or(ProjectError::NotFound)?;
    let project_name: String = row.get(1).map_err(ProjectError::from)?;
    let root: Option<String> = row.get(2).map_err(ProjectError::from)?;
    drop(projects);
    let candidate = DiscussSessionId::new();
    tx.execute(RESERVE_SESSION, (project_id, provider, purpose, candidate.to_string()))
        .await
        .map_err(ProjectError::from)?;
    let mut rows = tx
        .query(GET_SESSION, (project_id, provider, purpose))
        .await
        .map_err(ProjectError::from)?;
    let stored: String = rows
        .next()
        .await
        .map_err(ProjectError::from)?
        .ok_or(ProjectError::NotFound)?
        .get(0)
        .map_err(ProjectError::from)?;
    drop(rows);
    tx.commit().await.map_err(ProjectError::from)?;
    let id: DiscussSessionId = stored.parse().map_err(|_| ProjectError::TaskDataInvalid)?;

    match dispatch_load_session(context, LoadSessionInput { discuss_session_id: id }).await {
        Ok(output) if has_provider_session(output.session.acp_session_id.as_deref()) => return Ok(id),
        // Corv's atomic launch checks its worker registry before spawning, so an
        // in-flight connection is retained while an orphaned anchor is retried.
        Ok(_) => {}
        Err(DiscussError::SessionNotFound { .. }) => {}
        Err(error) => return Err(error.into()),
    }

    let launch_config = sonya_launch_config(compose_sonya_tooling(config_dir, context, project_id, tooling).await?);
    // With a project root Corv writes the Team into `<root>/.opencode` and launches there; a rootless
    // project starts in Corv's discuss folder, which already holds the installed Team, as Sluice does.
    let (launch_config, session_cwd) = match root {
        Some(root) => (Some(launch_config.unwrap_or_default()), Some(PathBuf::from(root))),
        None => (launch_config, None),
    };
    let configured = launch_config.is_some();
    let scope = if purpose == "welcome" {
        session_names::WELCOME
    } else {
        &project_name
    };
    let name = Some(session_names::agent(session_names::SONYA, &[scope]));
    match start_sonya_team(context, provider, id, name.clone(), launch_config, session_cwd).await {
        Ok(()) => Ok(id),
        Err(error) if configured && launch_config_unsupported(&error) => {
            start_sonya_team(context, provider, id, name, None, None).await?;
            Ok(id)
        }
        Err(error) => Err(error.into()),
    }
}

async fn compose_sonya_tooling(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    tooling: &SessionLaunchConfig,
) -> Result<Option<SessionLaunchConfig>, YachError> {
    let store = CapabilityStore {
        config_dir: config_dir.to_owned(),
        bus_requests: context.clone(),
    };
    let agent = CapabilitySubject::Agent(LEADER.to_owned());
    let team = CapabilitySubject::Team(LEADER.to_owned());
    let agent_sets = store
        .resolve_assignment(project_id.to_owned(), agent.clone())
        .await?;
    let team_sets = store
        .resolve_assignment(project_id.to_owned(), team.clone())
        .await?;
    let mut launch = tooling.clone();
    for subject in [
        (!agent_sets.is_empty()).then_some(&agent),
        (!team_sets.is_empty()).then_some(&team),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(composed) =
            compose_project_chat_tooling(config_dir, context, project_id, Some(subject), &launch).await?
        {
            launch = composed;
        }
    }
    Ok(compose_project_chat_tooling(config_dir, context, project_id, None, &launch).await?)
}

/// Start reconciliation only in the verified execution workspace.
pub(crate) async fn start_reconciliation_session(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    provider: &str,
    id: DiscussSessionId,
    session_name: String,
    session_cwd: PathBuf,
) -> Result<(), YachError> {
    let launch = compose_sonya_tooling(config_dir, context, project_id, &SessionLaunchConfig::default()).await?;
    start_sonya_team(
        context,
        provider,
        id,
        Some(session_name),
        Some(launch.unwrap_or_default()),
        Some(session_cwd),
    )
    .await?;
    Ok(())
}

/// Find a provider reserved for the project's Sonya session.
pub(crate) async fn project_sonya_provider(config_dir: &Path, project_id: &str) -> Result<Option<String>, YachError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_PROJECT_PROVIDER, (project_id,))
        .await
        .map_err(ProjectError::from)?;
    rows.next()
        .await
        .map_err(ProjectError::from)?
        .map(|row| row.get(0).map_err(ProjectError::from))
        .transpose()
        .map_err(Into::into)
}

/// Each project's Sonya chat with the project it belongs to: (session, project ID, project name).
pub(crate) async fn project_sonya_sessions(
    config_dir: &Path,
) -> Result<Vec<(DiscussSessionId, ProjectId, String)>, YachError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LIST_PROJECT_SESSIONS, ())
        .await
        .map_err(ProjectError::from)?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await.map_err(ProjectError::from)? {
        let session: String = row.get(0).map_err(ProjectError::from)?;
        let Ok(session) = session.parse() else { continue };
        sessions.push((
            session,
            ProjectId(row.get(1).map_err(ProjectError::from)?),
            row.get(2).map_err(ProjectError::from)?,
        ));
    }
    Ok(sessions)
}

/// Installs Sonya's Team for the provider and starts her session on it.
async fn start_sonya_team(
    context: &BusRpcContext,
    provider: &str,
    id: DiscussSessionId,
    session_name: Option<String>,
    launch_config: Option<SessionLaunchConfig>,
    session_cwd: Option<PathBuf>,
) -> Result<(), DiscussError> {
    dispatch_install_team_and_start_session(
        context,
        InstallTeamAndStartSessionInput {
            leader_id: LEADER.to_owned(),
            provider_name: provider.to_owned(),
            discuss_session_id: id,
            setup: DiscussSessionSetup::Team {
                leader_id: LEADER.to_owned(),
            },
            session_name,
            launch_config,
            session_cwd,
            application_mcp_enabled: Some(true),
        },
    )
    .await
    .map(|_| ())
}

fn has_provider_session(id: Option<&str>) -> bool {
    id.is_some_and(|id| !id.is_empty())
}

/// Corv's only signal that a provider plugin cannot take a session launch configuration.
fn launch_config_unsupported(error: &DiscussError) -> bool {
    matches!(error, DiscussError::Validation { message } if message == UNSUPPORTED_LAUNCH_CONFIG)
}

/// Requests a configured launch only when there is something to configure; an empty
/// configuration would force a private provider process that only some providers support.
fn sonya_launch_config(config: Option<SessionLaunchConfig>) -> Option<SessionLaunchConfig> {
    config.filter(|config| {
        !(config.rule_sources.is_empty()
            && config.mcp_servers.is_empty()
            && config.plugin_references.is_empty()
            && config.cli_tools.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use corv::SessionLaunchConfig;

    use super::{has_provider_session, sonya_launch_config};
    #[test]
    fn failed_anchor_requires_retry_but_provider_session_is_retained() {
        assert!(!has_provider_session(None));
        assert!(!has_provider_session(Some("")));
        assert!(has_provider_session(Some("provider-session")));
    }

    #[test]
    fn sonya_team_launch_configures_only_explicit_tooling() {
        assert!(sonya_launch_config(None).is_none());
        assert!(sonya_launch_config(Some(SessionLaunchConfig::default())).is_none());

        let explicit = SessionLaunchConfig {
            plugin_references: vec!["example-plugin".to_owned()],
            ..Default::default()
        };
        let result = sonya_launch_config(Some(explicit)).unwrap();
        assert_eq!(result.plugin_references, ["example-plugin"]);
        assert!(result.rule_sources.is_empty());
    }
}
