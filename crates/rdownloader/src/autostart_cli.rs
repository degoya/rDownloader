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
