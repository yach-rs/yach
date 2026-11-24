use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::{
    DiscussError, DiscussSessionId, DiscussSessionSetup, DiscussStreamingService, EnsureAttachedSessionInput,
    EnsureAttachedSessionOutcome, InstallTeamAndStartSessionInput, LoadSessionInput, SessionLaunchConfig,
    dispatch_install_team_and_start_session, dispatch_load_session,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, OnceCell};
use turso::transaction::TransactionBehavior;
use turso::{Connection, Row};

use crate::ticket::{
    CapabilityStore, CapabilitySubject, CreateJustDoItInput, EntryStatus, GetTicketInput, LaunchCurrentStageInput,
    ProjectId, TicketError, TicketId, TicketState, compose_project_chat_tooling, dispatch_create_just_do_it,
    dispatch_get_ticket, dispatch_launch_current_stage,
};
use crate::utils::{database::open_local_db, error::YachError};

use super::messages::SonyaScopeSession;
use super::{GET_PROJECT_SQL, ProjectError, ensure_sonya_project};

const RESERVE_SESSION: &str = include_str!("queries/reserve_sonya_session.sql");
const GET_SESSION: &str = include_str!("queries/get_sonya_session.sql");
const GET_PROJECT_PROVIDER: &str = include_str!("queries/get_sonya_provider.sql");
const RESERVE_SCOPE_SESSION: &str = include_str!("queries/reserve_sonya_scope_session.sql");
const GET_SCOPE_SESSION: &str = include_str!("queries/get_sonya_scope_session.sql");
const GET_TICKET_PROJECT: &str = include_str!("queries/get_sonya_ticket_project.sql");
const LEADER: &str = "chief-of-staff";
enum AgentSessionName {
    Sonya,
    Welcome,
}

impl AgentSessionName {
    const fn stable_name(&self) -> &'static str {
        match self {
            Self::Sonya => "Sonya",
            Self::Welcome => "Welcome Aboard",
        }
    }
}

enum NudgeName {
    Welcome,
    Shape,
    Connect,
    Recall,
    TurnEverythingOn,
}

impl NudgeName {
    const fn stable_name(&self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Shape => "Shape",
            Self::Connect => "Connect",
            Self::Recall => "Recall",
            Self::TurnEverythingOn => "Turn Everything On",
        }
    }
}

fn agent_session_name(agent: &str, scope: &str) -> String {
    [agent, scope].join(" | ")
}
/// Corv's validation message for providers without configured launches; a machine identity, not display text.
const UNSUPPORTED_LAUNCH_CONFIG: &str = "Provider does not support session launch configuration";

// Prevent a second caller starting the same reserved id before Discuss persists it.
static START_LOCK: Mutex<()> = Mutex::const_new(());
static NUDGE_LOCK: Mutex<()> = Mutex::const_new(());
static SCOPE_ENSURES: Mutex<Vec<Weak<PendingScopeEnsure>>> = Mutex::const_new(Vec::new());

/// The durable owner of one Sonya conversation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SonyaScope {
    Application,
    Project { project_id: ProjectId },
    Ticket { ticket_id: TicketId },
}

/// Reserve an association or also start its provider session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EnsureMode {
    Reserve,
    Launch,
}

/// Result of ensuring a Sonya association.
#[derive(Clone)]
pub(crate) struct ScopeSession {
    pub(crate) session_id: DiscussSessionId,
    pub(crate) provider: String,
    pub(crate) deferred: bool,
}

pub(crate) struct ScopeSessionSpec<'a> {
    pub(crate) config_dir: &'a Path,
    pub(crate) context: &'a BusRpcContext,
    pub(crate) discuss: Option<&'a dyn DiscussStreamingService>,
    pub(crate) scope: SonyaScope,
    pub(crate) mode: EnsureMode,
    pub(crate) provider: &'a str,
    pub(crate) tooling: &'a SessionLaunchConfig,
}

struct PendingScopeEnsure {
    config_dir: PathBuf,
    scope: SonyaScope,
    mode: EnsureMode,
    provider: String,
    tooling: serde_json::Value,
    has_discuss: bool,
    result: OnceCell<ScopeSession>,
}

/// Reserve and optionally launch the scope's pinned Sonya conversation.
/// An absent Corv anchor launches under the same ID, whether reserved or removed.
pub(crate) async fn ensure_scope_session(spec: ScopeSessionSpec<'_>) -> Result<ScopeSession, YachError> {
    require_active_ticket(spec.context, &spec.scope).await?;
    let Ok(tooling) = serde_json::to_value(spec.tooling) else {
        return ensure_scope_session_once(spec).await;
    };
    let ensure = {
        let mut pending = SCOPE_ENSURES.lock().await;
        pending.retain(|entry| entry.strong_count() > 0);
        if let Some(ensure) = pending.iter().filter_map(Weak::upgrade).find(|entry| {
            entry.result.get().is_none()
                && entry.config_dir.as_path() == spec.config_dir
                && entry.scope == spec.scope
                && entry.mode == spec.mode
                && entry.provider == spec.provider
                && entry.tooling == tooling
                && entry.has_discuss == spec.discuss.is_some()
        }) {
            ensure
        } else {
            let ensure = Arc::new(PendingScopeEnsure {
                config_dir: spec.config_dir.to_owned(),
                scope: spec.scope.clone(),
                mode: spec.mode,
                provider: spec.provider.to_owned(),
                tooling,
                has_discuss: spec.discuss.is_some(),
                result: OnceCell::new(),
            });
            pending.push(Arc::downgrade(&ensure));
            ensure
        }
    };
    ensure
        .result
        .get_or_try_init(|| ensure_scope_session_once(spec))
        .await
        .cloned()
}

async fn ensure_scope_session_once(spec: ScopeSessionSpec<'_>) -> Result<ScopeSession, YachError> {
    let _guard = START_LOCK.lock().await;
    require_active_ticket(spec.context, &spec.scope).await?;
    let (kind, project_key, ticket_key) = match &spec.scope {
        SonyaScope::Application => ("application", None, None),
        SonyaScope::Project { project_id } => ("project", Some(project_id.0.as_str()), None),
        SonyaScope::Ticket { ticket_id } => ("ticket", None, Some(ticket_id.0.as_str())),
    };
    let database = open_local_db(spec.config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let keys = (kind, project_key, ticket_key);
    let (stored, provider) = if let Some(existing) = read_scope_association(&connection, keys).await? {
        existing
    } else {
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .map_err(ProjectError::from)?;
        tx.execute(
            RESERVE_SCOPE_SESSION,
            (
                kind,
                project_key,
                ticket_key,
                spec.provider,
                DiscussSessionId::new().to_string(),
            ),
        )
        .await
        .map_err(ProjectError::from)?;
        let reserved = read_scope_association(&tx, keys)
            .await?
            .ok_or(ProjectError::NotFound)?;
        tx.commit().await.map_err(ProjectError::from)?;
        reserved
    };
    let id = stored.parse().map_err(|_| ProjectError::TaskDataInvalid)?;
    let mut result = ScopeSession {
        session_id: id,
        provider,
        deferred: false,
    };
    if spec.mode == EnsureMode::Reserve {
        return Ok(result);
    }
    let sonya = ensure_sonya_project(spec.config_dir).await?;
    let fallback_root = sonya.local_root()?.to_path_buf();
    let project_id = if let Some(ticket) = ticket_key {
        let mut rows = connection
            .query(GET_TICKET_PROJECT, (ticket,))
            .await
            .map_err(ProjectError::from)?;
        let row = rows
            .next()
            .await
            .map_err(ProjectError::from)?
            .ok_or(ProjectError::NotFound)?;
        row.get::<String>(0).map_err(ProjectError::from)?
    } else {
        project_key.unwrap_or(&sonya.id).to_owned()
    };
    let mut rows = connection
        .query(GET_PROJECT_SQL, (project_id.as_str(),))
        .await
        .map_err(ProjectError::from)?;
    let project = rows
        .next()
        .await
        .map_err(ProjectError::from)?
        .ok_or(ProjectError::NotFound)?;
    let project_name: String = project.get(1).map_err(ProjectError::from)?;
    let root: Option<String> = project.get(2).map_err(ProjectError::from)?;
    drop(rows);
    let cwd = if matches!(spec.scope, SonyaScope::Application) {
        fallback_root
    } else {
        root.map(PathBuf::from).unwrap_or(fallback_root)
    };
    let discuss = spec.discuss.ok_or(ProjectError::SonyaServiceUnavailable)?;
    require_active_ticket(spec.context, &spec.scope).await?;
    match discuss
        .ensure_attached_session(EnsureAttachedSessionInput {
            discuss_session_id: id,
            session_cwd: cwd.clone(),
        })
        .await
    {
        Ok(output) => match output.outcome {
            EnsureAttachedSessionOutcome::Ensured => return Ok(result),
            EnsureAttachedSessionOutcome::NeedsLaunch => {}
        },
        Err(DiscussError::SessionBusy { .. }) => {
            result.deferred = true;
            return Ok(result);
        }
        Err(error) => return Err(error.into()),
    }
    let launch = sonya_launch_config(
        compose_agent_tooling(spec.config_dir, spec.context, &project_id, LEADER, spec.tooling).await?,
    );
    let configured = launch.is_some();
    let name = Some(agent_session_name(AgentSessionName::Sonya.stable_name(), &project_name));
    require_active_ticket(spec.context, &spec.scope).await?;
    match start_agent_team(
        spec.context,
        &result.provider,
        id,
        LEADER,
        name.clone(),
        launch,
        Some(cwd.clone()),
    )
    .await
    {
        Ok(()) => {}
        Err(error) if configured && launch_config_unsupported(&error) => {
            require_active_ticket(spec.context, &spec.scope).await?;
            start_agent_team(spec.context, &result.provider, id, LEADER, name, None, Some(cwd)).await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(result)
}

async fn require_active_ticket(context: &BusRpcContext, scope: &SonyaScope) -> Result<(), YachError> {
    if let SonyaScope::Ticket { ticket_id } = scope {
        let ticket = dispatch_get_ticket(
            context,
            GetTicketInput {
                ticket_id: ticket_id.clone(),
            },
        )
        .await?
        .ticket;
        if ticket.state != TicketState::Active {
            return Err(ProjectError::TicketNotActive.into());
        }
    }
    Ok(())
}

async fn read_scope_association(
    connection: &Connection,
    keys: (&str, Option<&str>, Option<&str>),
) -> Result<Option<(String, String)>, ProjectError> {
    let mut rows = connection.query(GET_SCOPE_SESSION, keys).await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    Ok(Some((row.get(0)?, row.get(1)?)))
}

/// Ensure independent onboarding tickets, starting only Welcome.
pub async fn bootstrap_nudges(
    config_dir: &Path,
    context: &BusRpcContext,
    provider: &str,
) -> Result<Vec<TicketId>, YachError> {
    let _guard = NUDGE_LOCK.lock().await;
    let project = ensure_sonya_project(config_dir).await?;
    let nudges = [
        ("onboarding.welcome", NudgeName::Welcome),
        ("onboarding.shape", NudgeName::Shape),
        ("onboarding.connect", NudgeName::Connect),
        ("onboarding.recall", NudgeName::Recall),
        ("onboarding.turn_everything_on", NudgeName::TurnEverythingOn),
    ];
    let mut tickets = Vec::with_capacity(nudges.len());
    let mut welcome = None;
    for (key, title) in nudges {
        let created = dispatch_create_just_do_it(
            context,
            CreateJustDoItInput {
                project_id: project.id.clone(),
                title: title.stable_name().to_owned(),
                provider: provider.to_owned(),
                creation_key: Some(key.to_owned()),
                work_instruction: None,
            },
        )
        .await;
        let ticket = match created {
            Ok(output) => output.ticket,
            // Archived creation keys remain reserved; never recreate a deleted nudge.
            Err(TicketError::NotFound) => continue,
            Err(error) => return Err(error.into()),
        };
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

pub async fn ensure_researcher_session(
    config_dir: &Path,
    context: &BusRpcContext,
    room: crate::user::WorkshopRoom,
    project_id: &str,
    provider: &str,
    tooling: &SessionLaunchConfig,
) -> Result<DiscussSessionId, YachError> {
    let researcher = room.researcher();
    ensure_session(SessionSpec {
        config_dir,
        context,
        project_id,
        provider,
        purpose: researcher.purpose(),
        agent_id: researcher.agent_id(),
        display_name: researcher.stable_name(),
        tooling,
        fallback_without_config: false,
    })
    .await
}

struct SessionSpec<'a> {
    config_dir: &'a Path,
    context: &'a BusRpcContext,
    project_id: &'a str,
    provider: &'a str,
    purpose: &'a str,
    agent_id: &'a str,
    display_name: &'a str,
    tooling: &'a SessionLaunchConfig,
    fallback_without_config: bool,
}

async fn ensure_session(spec: SessionSpec<'_>) -> Result<DiscussSessionId, YachError> {
    let SessionSpec {
        config_dir,
        context,
        project_id,
        provider,
        purpose,
        agent_id,
        display_name,
        tooling,
        fallback_without_config,
    } = spec;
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
    if !fallback_without_config && root.is_none() {
        return Err(ProjectError::InvalidRoot.into());
    }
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

    let launch_config = compose_agent_tooling(config_dir, context, project_id, agent_id, tooling).await?;
    let launch_config = if fallback_without_config {
        sonya_launch_config(launch_config)
    } else {
        launch_config
    };
    // With a project root Corv writes the Team into `<root>/.opencode` and launches there; a rootless
    // project starts in Corv's discuss folder, which already holds the installed Team, as Sluice does.
    let (launch_config, session_cwd) = match root {
        Some(root) => (Some(launch_config.unwrap_or_default()), Some(PathBuf::from(root))),
        None => (launch_config, None),
    };
    let configured = launch_config.is_some();
    let scope = if purpose == "welcome" {
        AgentSessionName::Welcome.stable_name()
    } else {
        &project_name
    };
    let name = Some(agent_session_name(display_name, scope));
    match start_agent_team(
        context,
        provider,
        id,
        agent_id,
        name.clone(),
        launch_config,
        session_cwd,
    )
    .await
    {
        Ok(()) => Ok(id),
        Err(error) if fallback_without_config && configured && launch_config_unsupported(&error) => {
            start_agent_team(context, provider, id, agent_id, name, None, None).await?;
            Ok(id)
        }
        Err(error) => Err(error.into()),
    }
}

async fn compose_agent_tooling(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    agent_id: &str,
    tooling: &SessionLaunchConfig,
) -> Result<Option<SessionLaunchConfig>, YachError> {
    let store = CapabilityStore {
        config_dir: config_dir.to_owned(),
        bus_requests: context.clone(),
    };
    let agent = CapabilitySubject::Agent(agent_id.to_owned());
    let team = CapabilitySubject::Team(agent_id.to_owned());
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

/// Find a provider reserved for the project's Sonya session.
pub async fn project_sonya_provider(config_dir: &Path, project_id: &str) -> Result<Option<String>, YachError> {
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

/// Installs Sonya's Team for the provider and starts her session on it.
async fn start_agent_team(
    context: &BusRpcContext,
    provider: &str,
    id: DiscussSessionId,
    agent_id: &str,
    session_name: Option<String>,
    launch_config: Option<SessionLaunchConfig>,
    session_cwd: Option<PathBuf>,
) -> Result<(), DiscussError> {
    dispatch_install_team_and_start_session(
        context,
        InstallTeamAndStartSessionInput {
            leader_id: agent_id.to_owned(),
            provider_name: provider.to_owned(),
            discuss_session_id: id,
            setup: DiscussSessionSetup::Team {
                leader_id: agent_id.to_owned(),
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

const LIST_SCOPE_SESSIONS: &str = include_str!("queries/list_sonya_scope_sessions.sql");
const GET_SCOPE_FOR_SESSION: &str = include_str!("queries/get_sonya_scope_for_session.sql");

/// Decode a stored scope, rejecting malformed owner columns.
fn decode_scope(row: &Row) -> Result<SonyaScope, ProjectError> {
    let kind: String = row.get(0)?;
    let project: Option<String> = row.get(1)?;
    let ticket: Option<String> = row.get(2)?;
    match (kind.as_str(), project, ticket) {
        ("application", None, None) => Ok(SonyaScope::Application),
        ("project", Some(project_id), None) => Ok(SonyaScope::Project {
            project_id: ProjectId(project_id),
        }),
        ("ticket", None, Some(ticket_id)) => Ok(SonyaScope::Ticket {
            ticket_id: TicketId(ticket_id),
        }),
        _ => Err(ProjectError::TaskDataInvalid),
    }
}

/// List all persisted scope associations.
pub(super) async fn list_scope_sessions(config_dir: &Path) -> Result<Vec<SonyaScopeSession>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_SCOPE_SESSIONS, ()).await?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        let stored: String = row.get(4)?;
        sessions.push(SonyaScopeSession {
            scope: decode_scope(&row)?,
            provider: row.get(3)?,
            session_id: stored.parse().map_err(|_| ProjectError::TaskDataInvalid)?,
        });
    }
    Ok(sessions)
}

/// Find the scope associated with a session.
pub(super) async fn scope_for_session(
    config_dir: &Path,
    session_id: DiscussSessionId,
) -> Result<Option<SonyaScope>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_SCOPE_FOR_SESSION, (session_id.to_string(),))
        .await?;
    rows.next().await?.map(|row| decode_scope(&row)).transpose()
}
