//! `soulshale.commands` for plugins (ABI 2): console commands and command trees of players.

use soulshale_abi::v2::Uuid;
use soulshale_plugin_host::v2::{Caller, CommandsGlobal, Error, Result};

use super::Services;

impl CommandsGlobal for Services {
    fn run_console(&self, caller: &Caller<'_>, line: &str) -> Result<()> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let handle = global.handle.get().ok_or_else(Error::wrong_phase)?;
        log::debug!("[{}] runs the console command: {line}", caller.id());
        handle.console(line.to_owned());
        Ok(())
    }

    fn update(&self, _caller: &Caller<'_>, player: Uuid) -> Result<()> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let player = player.to_u128();
        if global
            .players
            .connection(crate::player_list::Uuid(player))
            .is_none()
        {
            return Err(Error::not_found("the player is offline"));
        }
        crate::commands::permissions_changed(&global, player);
        Ok(())
    }
}
