//! Workspace setup files: the committed `.config/yach.toml` and the personal `.config/yach.local.toml`.
//! Both are read from the project folder on disk; every command needs the user's approval before it runs.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aves::tasks::{ShellRunSpec, ShellTerminalCause, run_shell};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{SetupCommandFailure, WorkspaceError};
use crate::utils::database::open_local_db;

const APPROVED_SQL: &str = include_str!("queries/setup_approved_commands.sql");
const APPROVE_SQL: &str = include_str!("queries/setup_approve_command.sql");
const PROJECT_FILE: &str = ".config/yach.toml";
const PERSONAL_FILE: &str = ".config/yach.local.toml";
/// Bounds one setup command; takeoff waits for it, so it must stay finite.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// Which setup file a command comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SetupFile {
    /// `.config/yach.toml`, committed with the project.
    Project,
    /// `.config/yach.local.toml`, the user's own.
    Personal,
}

/// When a setup command runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SetupHook {
    /// In a fresh workspace, before the phase's flow starts; a failure fails the phase.
    Takeoff,
    /// After successful takeoff, without holding the phase or landing.
    Background,
    /// After the landing is captured and before the workspace is released; a failure is only logged.
    Landing,
}

/// One command from a setup file and whether the user has approved its exact text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSetupCommand {
    pub file: SetupFile,
    pub hook: SetupHook,
    pub command: String,
    pub approved: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupFileContents {
    #[serde(default)]
    takeoff: Vec<String>,
    #[serde(default)]
    background: Vec<String>,
    #[serde(default)]
    landing: Vec<String>,
    #[serde(default)]
    commits: CommitSettings,
}

/// How Yach writes the commits that land on the user's branches.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitSettings {
    /// Sign landing commits with the key and format set in the user's Git config.
    sign: Option<bool>,
}

/// Whether landing commits are signed; the personal file wins over the project file when it says.
pub(super) async fn sign_commits(project_root: &Path) -> Result<bool, WorkspaceError> {
    let project = read_file(&project_root.join(PROJECT_FILE))
        .await?
        .commits
        .sign;
    let personal = read_file(&project_root.join(PERSONAL_FILE))
        .await?
        .commits
        .sign;
    Ok(personal.or(project).unwrap_or(false))
}

/// Every command in both files, project first, in file order.
pub(crate) async fn list_setup(
    config_dir: &Path,
    project_id: &str,
    project_root: &Path,
) -> Result<Vec<WorkspaceSetupCommand>, WorkspaceError> {
    let approved = approved_commands(config_dir, project_id).await?;
    let mut commands = Vec::new();
    for (file, name) in [(SetupFile::Project, PROJECT_FILE), (SetupFile::Personal, PERSONAL_FILE)] {
        let contents = read_file(&project_root.join(name)).await?;
        for (hook, list) in [
            (SetupHook::Takeoff, contents.takeoff),
            (SetupHook::Background, contents.background),
            (SetupHook::Landing, contents.landing),
        ] {
            commands.extend(list.into_iter().map(|command| WorkspaceSetupCommand {
                file,
                hook,
                approved: approved.contains(&command),
                command,
            }));
        }
    }
    Ok(commands)
}

/// Records the user's approval of one exact command for this project.
pub(crate) async fn approve_setup_command(
    config_dir: &Path,
    project_id: &str,
    command: &str,
) -> Result<(), WorkspaceError> {
    let now: i64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| elapsed.as_secs().try_into().ok())
        .ok_or(WorkspaceError::RetentionClock)?;
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(APPROVE_SQL, (project_id, command, now))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    Ok(())
}

/// Runs one hook's commands in the workspace, project file first.
/// Background setup skips unapproved commands and logs failures without stopping the rest.
pub(super) async fn run_setup(
    config_dir: &Path,
    project_id: &str,
    project_root: &Path,
    workspace: &Path,
    hook: SetupHook,
) -> Result<(), WorkspaceError> {
    let commands = list_setup(config_dir, project_id, project_root)
        .await?
        .into_iter()
        .filter(|command| command.hook == hook)
        .collect::<Vec<_>>();
    let pending = commands
        .iter()
        .filter(|command| !command.approved)
        .map(|command| command.command.as_str())
        .collect::<HashSet<_>>()
        .len();
    if pending > 0 && hook != SetupHook::Background {
        return Err(WorkspaceError::SetupNotApproved { pending });
    }
    if pending > 0 {
        tracing::warn!(
            project_id,
            pending,
            "Skipping unapproved background workspace setup commands"
        );
    }
    let project = project_root
        .to_str()
        .ok_or(WorkspaceError::HandedOverPathInvalid)?;
    let root = workspace
        .to_str()
        .ok_or(WorkspaceError::HandedOverPathInvalid)?;
    let preamble = [
        "export YACH_PROJECT_PATH=",
        &quoted(project),
        "\nexport YACH_WORKSPACE_PATH=",
        &quoted(root),
        "\n",
    ]
    .concat();
    for command in commands.into_iter().filter(|command| command.approved) {
        let spec = ShellRunSpec {
            interpreter: "sh".to_owned(),
            script: [preamble.as_str(), command.command.as_str()].concat(),
            cwd: workspace.to_path_buf(),
            timeout: COMMAND_TIMEOUT,
            output: None,
        };
        // The sender stays alive for the whole run, so the runner is never told to terminate early.
        let (_terminate, receiver) = oneshot::channel();
        let terminal = run_shell(spec, receiver).await;
        let detail = match terminal.cause {
            ShellTerminalCause::Exited { code: 0 } => continue,
            ShellTerminalCause::Exited { code } => SetupCommandFailure::ExitCode(code),
            ShellTerminalCause::Signaled { .. } => SetupCommandFailure::Signaled,
            ShellTerminalCause::TimedOut { .. } => SetupCommandFailure::TimedOut,
            ShellTerminalCause::Cancelled => SetupCommandFailure::Cancelled,
            ShellTerminalCause::SpawnFailed { .. } => SetupCommandFailure::SpawnFailed,
            ShellTerminalCause::PostSpawnFailed { .. } | ShellTerminalCause::OutputUnavailable => {
                SetupCommandFailure::RunnerFailed
            }
        };
        tracing::warn!(command = %command.command, stderr = %terminal.stderr, "workspace setup command failed");
        if hook == SetupHook::Background {
            continue;
        }
        return Err(WorkspaceError::SetupCommandFailed {
            command: command.command,
            detail,
        });
    }
    Ok(())
}

async fn approved_commands(config_dir: &Path, project_id: &str) -> Result<HashSet<String>, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(APPROVED_SQL, (project_id,))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let mut approved = HashSet::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    {
        approved.insert(
            row.get::<String>(0)
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
        );
    }
    Ok(approved)
}

/// A missing file is an empty one.
async fn read_file(path: &Path) -> Result<SetupFileContents, WorkspaceError> {
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(SetupFileContents::default()),
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    toml::from_str(&text).map_err(|error| WorkspaceError::SetupFileInvalid {
        path: path.to_path_buf(),
        source: Box::new(error),
    })
}

/// Single-quotes a value for `sh`.
fn quoted(value: &str) -> String {
    ["'", &value.replace('\'', "'\\''"), "'"].concat()
}

#[cfg(test)]
mod tests {
    use super::{PERSONAL_FILE, PROJECT_FILE, SetupFileContents, quoted, sign_commits};

    #[tokio::test]
    async fn commit_signing_is_opt_in_and_the_personal_file_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".config")).unwrap();
        assert!(!sign_commits(dir.path()).await.unwrap());
        std::fs::write(dir.path().join(PROJECT_FILE), "[commits]\nsign = true\n").unwrap();
        assert!(sign_commits(dir.path()).await.unwrap());
        std::fs::write(dir.path().join(PERSONAL_FILE), "[commits]\nsign = false\n").unwrap();
        assert!(!sign_commits(dir.path()).await.unwrap());
        std::fs::write(dir.path().join(PROJECT_FILE), "[commits]\nsigned = true\n").unwrap();
        assert!(sign_commits(dir.path()).await.is_err());
    }

    #[test]
    fn setup_files_accept_optional_background_commands() {
        let contents: SetupFileContents =
            toml::from_str("takeoff = [\"direnv allow\"]\nbackground = [\"cargo fetch\"]\nlanding = []\n")
                .expect("valid setup file");
        assert_eq!(contents.takeoff, ["direnv allow"]);
        assert_eq!(contents.background, ["cargo fetch"]);
        assert!(contents.landing.is_empty());
        assert!(
            toml::from_str::<SetupFileContents>("takeoff = []")
                .unwrap()
                .background
                .is_empty()
        );
        assert!(toml::from_str::<SetupFileContents>("[pre-start]\ncargo = \"x\"\n").is_err());
    }

    #[test]
    fn paths_are_single_quoted_for_sh() {
        assert_eq!(quoted("/a/b"), "'/a/b'");
        assert_eq!(quoted("/it's"), "'/it'\\''s'");
    }
}
