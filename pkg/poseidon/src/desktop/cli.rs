//! Native CLI and Aves machine pairing commands.

use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use futures_util::StreamExt;
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::time::sleep;
use zeroize::Zeroizing;

use aves::auth::{AuthSudoService, PairingInvitation};
use aves::bus::SetPeerConnectivityInput;
use aves::messages::{CreateInvitationInput, FirstContactInput, ListPairingCandidatesInput};

use hades::app::YachBackend;

use super::cli_labels as labels;
#[cfg(feature = "qa")]
use super::qa::{ABOUT as QA_ABOUT, QaCommand};
use crate::enclave::{EnclaveError, ReadRootStateInput, RootMechanismKind, RootStatus, SecretString, UnlockRootInput};
use crate::project::{ConfirmConnectionInput, ConnectionIntent, ProjectSudoService, StagePairingAdoptionInput};

use hades::utils::error::YachError;

#[derive(Parser)]
#[command(
    name = "yach",
    version = version_info(),
    about = labels::ABOUT,
    max_term_width = 120
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
    /// Use a specific Yach configuration directory.
    #[arg(long, short, global = true, env = "YACH_CONFIG", help = labels::CONFIG_HELP)]
    pub config: Option<PathBuf>,
    /// Use a specific Yach data directory.
    #[arg(long, global = true, help = labels::DATA_DIR_HELP)]
    pub data_dir: Option<PathBuf>,
    /// Enable verbose diagnostic logging.
    #[arg(long, short, global = true, env = "YACH_VERBOSE", help = labels::VERBOSE_HELP)]
    pub verbose: bool,
    /// Write logs to the daily-rotated file under the data directory.
    #[arg(long, global = true, help = labels::LOG_FILE_HELP)]
    pub log_file: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run the complete runtime without opening a window.
    #[command(about = labels::DAEMON_HELP)]
    Daemon {
        /// Unlock a locally held root with a password entered on the terminal.
        #[arg(long, help = labels::DAEMON_UNLOCK_HELP)]
        unlock: bool,
    },
    /// Print version information and exit.
    #[command(about = labels::VERSION_HELP)]
    Version,
    /// Pair this installation with another Aves-based machine.
    #[command(about = labels::MACHINES_HELP)]
    Machines {
        #[command(subcommand)]
        command: MachinesCommand,
    },
    /// Drive a headless QA session (developer tooling).
    #[cfg(feature = "qa")]
    #[command(about = QA_ABOUT)]
    Qa(QaCommand),
}

/// Unlocks a password-protected root only after an explicit local-terminal request.
pub(crate) async fn unlock_daemon(app: &YachBackend) -> Result<(), YachError> {
    let enclave = app.enclave_management_service();
    let root = enclave.read_root_state(ReadRootStateInput {}).await?;
    match root.status {
        RootStatus::Rootless | RootStatus::Plaintext { .. } | RootStatus::Unlocked { .. } => return Ok(()),
        RootStatus::Locked { .. } => {}
    }
    let mechanisms: Vec<_> = root
        .mechanisms
        .into_iter()
        .filter(|mechanism| mechanism.kind == RootMechanismKind::Password)
        .collect();
    if mechanisms.is_empty() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, labels::DAEMON_NO_PASSWORD).into());
    }
    let passphrase = prompt_password().await?;
    for mechanism in mechanisms {
        match enclave
            .unlock_root(UnlockRootInput {
                mechanism_id: mechanism.id,
                passphrase: passphrase.clone(),
            })
            .await
        {
            Ok(_) => return Ok(()),
            Err(EnclaveError::WrongPassphrase) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(EnclaveError::WrongPassphrase.into())
}

struct RawTerminal;

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

/// Read hidden input from a local terminal; dropping this future restores terminal mode.
async fn prompt_password() -> io::Result<SecretString> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::new(io::ErrorKind::NotConnected, labels::DAEMON_TTY_REQUIRED));
    }
    #[cfg(unix)]
    let terminal = "/dev/tty";
    #[cfg(windows)]
    let terminal = "CONOUT$";
    let mut output = OpenOptions::new().write(true).open(terminal)?;
    write!(output, "{}", labels::DAEMON_PASSWORD_PROMPT)?;
    output.flush()?;
    let mut events = EventStream::new();
    enable_raw_mode()?;
    let _raw = RawTerminal;
    let mut password = Zeroizing::new(String::new());
    while let Some(event) = events.next().await {
        if let Event::Key(key) = event? {
            if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                continue;
            }
            match key.code {
                KeyCode::Enter => {
                    write!(output, "\r\n")?;
                    return Ok(SecretString::new(std::mem::take(&mut *password)));
                }
                KeyCode::Backspace => {
                    password.pop();
                }
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        labels::DAEMON_UNLOCK_CANCELLED,
                    ));
                }
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    password.push(character);
                }
                _ => {}
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        labels::DAEMON_UNLOCK_CANCELLED,
    ))
}

#[derive(Subcommand)]
pub enum MachinesCommand {
    /// Create an invitation and wait for an authenticated machine.
    #[command(about = labels::INVITE_HELP)]
    Invite,
    /// Accept an invitation from another Aves-based machine.
    #[command(about = labels::ACCEPT_HELP)]
    Accept { invitation: PairingInvitation },
}

pub(crate) async fn run_cmd(command: MachinesCommand, app: Arc<YachBackend>) -> Result<(), YachError> {
    let bus = app.bus_sudo_service();
    bus.set_peer_connectivity(SetPeerConnectivityInput { enabled: true })
        .await?;
    let auth = app.auth_sudo_service();
    match command {
        MachinesCommand::Invite => invite(auth, app.project_sudo_service()).await,
        MachinesCommand::Accept { invitation } => accept(invitation, auth, app.project_sudo_service()).await,
    }
}

pub fn run_version() {
    println!("{}", labels::version_output(&version_info()));
}

fn version_info() -> String {
    let pkg_version = env!("CARGO_PKG_VERSION");
    let sha = option_env!("VERGEN_GIT_SHA")
        .filter(|value| *value != "VERGEN_IDEMPOTENT_OUTPUT")
        .unwrap_or(labels::UNKNOWN_REVISION);
    let describe = option_env!("VERGEN_GIT_DESCRIBE")
        .filter(|value| *value != "VERGEN_IDEMPOTENT_OUTPUT")
        .unwrap_or("");
    labels::version(pkg_version, sha, describe)
}

async fn invite(auth: Arc<dyn AuthSudoService>, project: Arc<dyn ProjectSudoService>) -> Result<(), YachError> {
    let existing = auth
        .list_pairing_candidates(ListPairingCandidatesInput {})
        .await?
        .candidates;
    let invitation = auth
        .create_invitation(CreateInvitationInput { ttl_seconds: 15 * 60 })
        .await?
        .invitation;
    println!("{}", labels::invitation(invitation));
    println!("{}", labels::INVITATION_EXPIRY);
    println!("{}", labels::WAITING_FOR_MACHINE);
    let candidate = loop {
        sleep(Duration::from_secs(2)).await;
        let candidates = auth
            .list_pairing_candidates(ListPairingCandidatesInput {})
            .await?
            .candidates;
        if let Some(candidate) = candidates
            .into_iter()
            .find(|candidate| !existing.contains(candidate))
        {
            break candidate;
        }
    };
    println!("{}", labels::authenticated_machine(candidate.clone()));
    if confirm(labels::TRUST_MACHINE).await? {
        project
            .confirm_connection(ConfirmConnectionInput {
                peer: candidate,
                intent: ConnectionIntent::SameUser,
            })
            .await?;
        println!("{}", labels::TRUSTED_LOCALLY);
    }
    Ok(())
}

async fn accept(
    invitation: PairingInvitation,
    auth: Arc<dyn AuthSudoService>,
    project: Arc<dyn ProjectSudoService>,
) -> Result<(), YachError> {
    println!("{}", labels::ACCEPT_ADOPTION_NOTICE);
    let peer = auth
        .first_contact(FirstContactInput {
            invitation,
            wait_for_confirmation: false,
        })
        .await?
        .peer;
    println!("{}", labels::authenticated_machine(peer.clone()));
    if confirm(labels::TRUST_MACHINE).await? {
        project
            .confirm_connection(ConfirmConnectionInput {
                peer: peer.clone(),
                intent: ConnectionIntent::SameUser,
            })
            .await?;
        project
            .stage_pairing_adoption(StagePairingAdoptionInput { source_machine: peer })
            .await?;
        println!("{}", labels::ADOPTION_RESTART_REQUIRED);
    }
    Ok(())
}

async fn confirm(prompt: &str) -> Result<bool, YachError> {
    println!("{}", labels::confirmation(prompt));
    let mut input = String::new();
    let mut stdin = BufReader::new(stdin());
    stdin.read_line(&mut input).await?;
    Ok(input.trim().eq_ignore_ascii_case("y"))
}
