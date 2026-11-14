use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use corv::{
    DiscussError, DiscussSessionId, DiscussSessionSetup, InstallTeamAndStartSessionInput, LoadSessionInput,
    SessionLaunchConfig, dispatch_install_team_and_start_session, dispatch_load_session,
};
use tokio::sync::Mutex;
use turso::transaction::TransactionBehavior;

use crate::application_ui::labels::first_touch as labels;
use crate::ticket::{
    CapabilityStore, CapabilitySubject, CreateJustDoItInput, EntryStatus, LaunchCurrentStageInput, TicketId,
    compose_project_chat_tooling, dispatch_create_just_do_it, dispatch_launch_current_stage,
};
use crate::utils::{database::open_local_db, error::YachError};

use super::{GET_PROJECT_SQL, ProjectError, ensure_sonya_project};

const RESERVE_SESSION: &str = include_str!("queries/reserve_sonya_session.sql");
const GET_SESSION: &str = include_str!("queries/get_sonya_session.sql");
const LEADER: &str = "chief-of-staff";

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
    let root: Option<String> = projects
        .next()
        .await
        .map_err(ProjectError::from)?
        .ok_or(ProjectError::NotFound)?
        .get(2)
        .map_err(ProjectError::from)?;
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
    let launch_config = compose_project_chat_tooling(config_dir, context, project_id, None, &launch).await?;
    let session_root = session_root(config_dir, project_id, root.as_deref()).await?;
    dispatch_install_team_and_start_session(
        context,
        InstallTeamAndStartSessionInput {
            leader_id: LEADER.to_owned(),
            provider_name: provider.to_owned(),
            discuss_session_id: id,
            setup: DiscussSessionSetup::Team {
                leader_id: LEADER.to_owned(),
            },
            session_name: None,
            // Team assets need the configured launch path even without permissions.
            launch_config: Some(sonya_launch_config(launch_config)),
            session_cwd: Some(session_root),
            application_mcp_enabled: Some(true),
        },
    )
    .await?;
    Ok(id)
}

/// Selects the handed-over root or creates a confined, project-specific session directory.
async fn session_root(config_dir: &Path, project_id: &str, root: Option<&str>) -> Result<PathBuf, YachError> {
    if let Some(root) = root {
        return Ok(PathBuf::from(root));
    }
    let mut path = tokio::fs::canonicalize(config_dir).await?;
    let mut components = vec![String::from("project-sessions")];
    // Hex encoding avoids interpreting a shared project identity as a filesystem path.
    for chunk in project_id.as_bytes().chunks(80) {
        let mut encoded = String::with_capacity(chunk.len() * 2);
        for byte in chunk {
            use std::fmt::Write as _;
            write!(&mut encoded, "{byte:02x}").map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        }
        components.push(encoded);
    }
    // A terminal component distinguishes an ID from another ID with the same prefix.
    components.push(String::from("session"));
    for component in components {
        path.push(component);
        match tokio::fs::create_dir(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
    }
    Ok(path)
}

fn has_provider_session(id: Option<&str>) -> bool {
    id.is_some_and(|id| !id.is_empty())
}

fn sonya_launch_config(config: Option<SessionLaunchConfig>) -> SessionLaunchConfig {
    config.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use corv::SessionLaunchConfig;

    use super::{has_provider_session, session_root, sonya_launch_config};

    #[tokio::test]
    async fn rootless_project_uses_its_confined_session_directory() {
        let config = tempfile::tempdir().unwrap();
        let root = session_root(config.path(), "../project", None)
            .await
            .unwrap();
        assert_eq!(
            root,
            config
                .path()
                .canonicalize()
                .unwrap()
                .join("project-sessions/2e2e2f70726f6a656374/session")
        );
        assert!(root.is_dir());
        assert_eq!(
            session_root(config.path(), "../project", None)
                .await
                .unwrap(),
            root
        );
        assert_ne!(session_root(config.path(), "another", None).await.unwrap(), root);
    }

    #[tokio::test]
    async fn bound_project_keeps_its_handed_over_root() {
        let config = tempfile::tempdir().unwrap();
        let root = session_root(config.path(), "project", Some("/handed-over/project"))
            .await
            .unwrap();
        assert_eq!(root, std::path::PathBuf::from("/handed-over/project"));
        assert!(!config.path().join("project-sessions").exists());
    }

    #[test]
    fn failed_anchor_requires_retry_but_provider_session_is_retained() {
        assert!(!has_provider_session(None));
        assert!(!has_provider_session(Some("")));
        assert!(has_provider_session(Some("provider-session")));
    }

    #[test]
    fn sonya_team_launch_keeps_explicit_tooling_without_inventing_permissions() {
        let empty = sonya_launch_config(None);
        assert!(empty.rule_sources.is_empty());
        assert!(empty.mcp_servers.is_empty());
        assert!(empty.plugin_references.is_empty());
        assert!(empty.cli_tools.is_empty());

        let explicit = SessionLaunchConfig {
            plugin_references: vec!["example-plugin".to_owned()],
            ..Default::default()
        };
        let result = sonya_launch_config(Some(explicit));
        assert_eq!(result.plugin_references, ["example-plugin"]);
        assert!(result.rule_sources.is_empty());
    }
}
