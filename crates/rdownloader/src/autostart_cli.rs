//! `rdownloader autostart install|remove`: the service's login entry (moved out of `main.rs`
//! whole, RD-1590-11).

use anyhow::{Context, Result};

use crate::{IntegrationArgs, IntegrationCommand};

pub(crate) fn run(args: IntegrationArgs) -> Result<()> {
    match args.command {
        IntegrationCommand::Install => {
            let executable = std::env::current_exe().context("locate rDownloader executable")?;
            rd_autostart::install(rd_autostart::Target::Server, &executable)?;
            println!("rDownloader service autostart installed for the next login.");
        }
        IntegrationCommand::Remove => {
            rd_autostart::remove(rd_autostart::Target::Server)?;
            println!("rDownloader service autostart removed.");
        }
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
