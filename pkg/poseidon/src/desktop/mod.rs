//! The desktop launch: command line, window and daemon runtime, single instance, tray and notifications.

mod application;
mod bridges;
mod cli;
#[expect(
    clippy::disallowed_macros,
    reason = "User-facing text formatting is centralized in the label catalogs"
)]
mod cli_labels;
mod instance;
mod logs;
#[cfg(feature = "qa")]
mod qa;
mod shutdown;
mod tray;

use clap::Parser;

use application::run_yach;
use cli::{Cli, Commands, run_version};
use hades::utils::error::YachError;

pub(crate) use cli::{run_cmd, unlock_daemon};
pub(crate) use instance::{Instance as YachInstance, LaunchKind};
pub(crate) use logs::{LoggingConfig, setup_tracing};
pub(crate) use shutdown::{Shutdown, until_requested, with_shutdown};
pub(crate) use tray::Tray;

pub(super) fn main() -> Result<(), YachError> {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Version) => {
            run_version();
            Ok(())
        }

        #[cfg(feature = "qa")]
        Some(Commands::Qa(command)) => qa::run_qa(command, cli.data_dir, cli.verbose),
        command => run_yach(cli.config, cli.data_dir, command, cli.verbose, cli.log_file),
    }
}
