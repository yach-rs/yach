#![expect(
    unused_crate_dependencies,
    reason = "Cargo passes library dependencies to this thin binary target as well"
)]

use clap::Parser;

use yach::{Cli, Commands, YachError, run_version, run_yach};

#[cfg(feature = "qa")]
use yach::run_qa;

fn main() -> Result<(), YachError> {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Version) => {
            run_version();
            Ok(())
        }

        #[cfg(feature = "qa")]
        Some(Commands::Qa(command)) => run_qa(command, cli.verbose),
        command => run_yach(cli.config, command, cli.verbose, cli.log_file),
    }
}
