//! Native CLI and Aves machine pairing commands.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::time::sleep;

use aves::auth::{AuthSudoService, PairingInvitation};
use aves::bus::SetPeerConnectivityInput;
use aves::messages::{CreateInvitationInput, FirstContactInput, ListPairingCandidatesInput, PairPeerInput};

use crate::application_ui::labels::cli as labels;
use crate::backend::YachBackend;
#[cfg(feature = "qa")]
use crate::qa::{ABOUT as QA_ABOUT, QaCommand};

use crate::utils::error::YachError;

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
    /// Use a specific Yach configuration and data directory.
    #[arg(long, short, global = true, env = "YACH_CONFIG", help = labels::CONFIG_HELP)]
    pub config: Option<PathBuf>,
    /// Enable verbose diagnostic logging.
    #[arg(long, short, global = true, env = "YACH_VERBOSE", help = labels::VERBOSE_HELP)]
    pub verbose: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run the complete runtime without opening a window.
    #[command(about = labels::DAEMON_HELP)]
    Daemon,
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
        MachinesCommand::Invite => invite(auth).await,
        MachinesCommand::Accept { invitation } => accept(invitation, auth).await,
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

async fn invite(auth: Arc<dyn AuthSudoService>) -> Result<(), YachError> {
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
        auth.pair_peer(PairPeerInput { peer: candidate }).await?;
        println!("{}", labels::TRUSTED_LOCALLY);
    }
    Ok(())
}

async fn accept(invitation: PairingInvitation, auth: Arc<dyn AuthSudoService>) -> Result<(), YachError> {
    let peer = auth
        .first_contact(FirstContactInput { invitation })
        .await?
        .peer;
    println!("{}", labels::authenticated_machine(peer.clone()));
    if confirm(labels::TRUST_MACHINE).await? {
        auth.pair_peer(PairPeerInput { peer }).await?;
        println!("{}", labels::TRUSTED_LOCALLY);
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
