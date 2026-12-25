//! `rdownloader autostart install|remove|status`: the service's login entry (moved out of
//! `main.rs` whole, RD-1590-11).

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use rd_autostart::{AutostartState, Removal, Target};

#[derive(Args)]
pub(crate) struct AutostartArgs {
    #[command(subcommand)]
    command: AutostartCommand,
}

#[derive(Subcommand)]
enum AutostartCommand {
    /// Registers the service for the next user login; an entry of another copy is replaced.
    Install,
    /// Removes this copy's per-user login registration; an entry of another copy stays.
    Remove,
    /// Says whether this copy starts at login, or which program does instead.
    Status,
}

pub(crate) fn run(args: AutostartArgs) -> Result<()> {
    let executable = std::env::current_exe().context("locate rDownloader executable")?;
    let state = || rd_autostart::state(Target::Server, &executable);
    match args.command {
        AutostartCommand::Install => {
            rd_autostart::install(Target::Server, &executable)?;
            println!("rDownloader service autostart installed for the next login.");
            if state() == AutostartState::SwitchedOff {
                println!("Start at login: {}.", AutostartState::SwitchedOff);
            }
        }
        AutostartCommand::Remove => match rd_autostart::remove(Target::Server, &executable)? {
            Removal::Removed => println!("rDownloader service autostart removed."),
            Removal::Kept(program) => println!(
                "Nothing removed. Start at login: {}.",
                AutostartState::Elsewhere(program)
            ),
        },
        AutostartCommand::Status => println!("Start at login: {}.", state()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The unit the autostart writes starts the service again on the code the service ends with.
    #[test]
    fn the_unit_and_the_service_name_the_same_restart_code() {
        assert_eq!(
            rd_autostart::RESTART_EXIT_CODE,
            rd_update::RESTART_EXIT_CODE
        );
    }
}
