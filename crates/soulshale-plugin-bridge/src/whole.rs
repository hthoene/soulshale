//! The world of a plugin's command. A command runs inside a step of its world, where only the
//! level is lent, not what the server keeps beside it ([`PluginPorts`]). Its calls run on the
//! level as a task's do ([`PluginWorld`]); those that need the rest of the world answer
//! `WRONG_OWNER` before they change anything and wait for the end of the step.

use std::sync::Arc;

use soulshale_abi::{Status, Uuid, status};
use soulshale_command_exec::{CommandFrame, LevelPorts, Parts};
#[cfg(doc)]
use soulshale_game::hooks::LentPlay;
use soulshale_game::hooks::{DamageWorld, HookWorld, Stand};
use soulshale_game::level::Level;
use soulshale_game::player::Connection;
use soulshale_plugin_host::api::write_behind::WriteBehind;
use soulshale_plugin_host::api::{Owned, Subject, World};
use soulshale_server_state::WorldId;

use super::{Hooks, LevelView, PluginFrame, PluginLevel, PluginPorts, PluginWorld};

/// The level of a running command with the server's frame.
struct CommandLevel<'a> {
    level: &'a mut Level,
    id: WorldId,
    dimension: String,
    frame: &'a dyn PluginFrame,
    /// The waiting writes a command's calls keep their place behind ([`PluginLevel::in_order`]);
    /// `None` in an event, where [`LevelView::on_standing`] looks at them itself.
    behind: Option<&'a WriteBehind>,
}

impl LevelPorts for CommandLevel<'_> {
    fn id(&self) -> WorldId {
        self.id
    }

    fn dimension(&self) -> &str {
        &self.dimension
    }

    fn level(&self) -> &Level {
        self.level
    }

    fn level_mut(&mut self) -> &mut Level {
        self.level
    }

    fn frame(&self) -> &dyn CommandFrame {
        self.frame.commands()
    }

    fn level_and_frame(&mut self) -> (&mut Level, &dyn CommandFrame) {
        (self.level, self.frame.commands())
    }
}

impl PluginLevel for CommandLevel<'_> {
    fn plugin_frame(&self) -> Arc<dyn PluginFrame> {
        self.frame.plugin_arc()
    }

    fn ports(&self) -> Result<&dyn PluginPorts, Status> {
        Err(status::WRONG_OWNER)
    }

    fn ports_mut(&mut self) -> Result<&mut dyn PluginPorts, Status> {
        Err(status::WRONG_OWNER)
    }

    fn in_order(&self, player: Option<u128>) -> Result<(), Status> {
        let subject = player.map_or(Subject::Any, |p| Subject::Entity(Uuid::from_u128(p)));
        let waits = self.behind.is_some_and(|b| b.precedes(&subject));
        if waits || (player.is_some() && crate::owners::player_out(&self.level.entities)) {
            return Err(status::WRONG_OWNER);
        }
        Ok(())
    }
}

impl Hooks<'_> {
    /// The view of a plugin's command that runs on `level`: it reads as an event's view, and
    /// its writes run on the whole level ([`LevelView::on_whole`]).
    pub fn command_view<'v>(
        &'v self,
        level: &'v mut Level,
        frame: &'v dyn PluginFrame,
    ) -> LevelView<'v> {
        let mut view = self.view(HookWorld::default());
        view.damage = Some(DamageWorld::Level(level));
        view.command = Some(frame);
        view
    }
}

/// The player `uuid` besides what its action holds, as the server's player list has it.
fn stand(parts: &Parts<'_>, uuid: u128) -> Option<Stand> {
    let players = &parts.roster.players;
    players.with(crate::player_list::Uuid(uuid), |entry| {
        // Nothing arrives at this end: the packets are the real connection's.
        let (_, inbound) = soulshale_protocol::inbound_queue(1);
        let mut connection = Connection::new(
            Arc::clone(&entry.sink),
            inbound,
            soulshale_base::Vec3::ZERO,
            false,
            false,
            &parts.roster.chat,
            Arc::clone(&entry.inbox),
        );
        connection.presence = Arc::clone(&entry.presence);
        Stand {
            profile: entry.info.profile.clone(),
            connection,
        }
    })
}

impl LevelView<'_> {
    /// Runs `f` on the whole level of the view's command, after the writes that wait and that the
    /// level can make; false when the view is not one, or while one still waits that moves what
    /// the player `subject` carries ([`WriteBehind::moves_items`]).
    pub(super) fn on_whole(
        &mut self,
        subject: &Subject,
        f: &mut dyn FnMut(&mut dyn World),
    ) -> bool {
        self.apply_waiting();
        if self.behind.is_some_and(|b| b.moves_items(subject)) {
            return false;
        }
        self.on_level(f)
    }

    /// Runs `f` on the whole level of an event whose site can let go of all of it: the acting
    /// player stands in the level meanwhile ([`LentPlay::stand_in`]). The writes that wait and
    /// that the level can make come first. False, with nothing done, where the site holds a
    /// part (or at an apply point in the middle of a step), or while a write still waits that
    /// moves what an acting player carries. A command's view has its own way ([`Self::on_whole`]):
    /// nobody stands in its level, so what that one refused would slip past the check here.
    pub(super) fn on_standing(&mut self, f: &mut dyn FnMut(&mut dyn World)) -> bool {
        if self.command.is_some() {
            return false;
        }
        let (Some(behind), Ok(id)) = (self.behind, u16::try_from(self.id).map(WorldId)) else {
            return false;
        };
        let Some(frame) = self.stacks.frame.get().and_then(std::sync::Weak::upgrade) else {
            return false;
        };
        let parts = frame.parts();
        let mut stands = |uuid| stand(&parts, uuid);
        let mut done = false;
        let mut run = |level: &mut Level| {
            let acting = level.entities.standing_players();
            let mut level = CommandLevel {
                level,
                id,
                dimension: parts.world.dimensions.name_or_overworld(id).to_owned(),
                frame: &*frame,
                behind: None,
            };
            let mut world = PluginWorld(&mut level, &*frame);
            world.apply_waiting();
            let waits = |uuid| behind.moves_items(&Subject::Entity(Uuid::from_u128(uuid)));
            if !acting.into_iter().any(waits) {
                f(&mut world);
                done = true;
            }
        };
        let stood = if self.play().is_some() {
            self.play_mut()
                .is_some_and(|play| play.stand_in(&mut stands, &mut run))
        } else if let Some(DamageWorld::Level(level)) = &mut self.damage {
            level.stand_in(&mut stands, &mut run)
        } else {
            false
        };
        stood && done
    }

    /// The write `f` on the whole level of an event ([`Self::on_standing`]); `WRONG_OWNER` where
    /// the event's site does not let go of it.
    pub(super) fn standing<R>(
        &mut self,
        mut f: impl FnMut(&mut dyn World) -> soulshale_plugin_host::api::Result<R>,
    ) -> soulshale_plugin_host::api::Result<R> {
        let mut done = None;
        self.on_standing(&mut |w| done = Some(f(w)));
        done.unwrap_or_else(|| Err(soulshale_plugin_host::api::Error::wrong_owner()))
    }

    /// Runs `f` on the level of the view's command; false when the view is not one.
    pub(super) fn on_level(&mut self, f: &mut dyn FnMut(&mut dyn World)) -> bool {
        let Some(frame) = self.command else {
            return false;
        };
        let (Ok(id), Some(DamageWorld::Level(level))) =
            (u16::try_from(self.id).map(WorldId), &mut self.damage)
        else {
            return false;
        };
        let dimensions = &frame.parts().world.dimensions;
        let mut level = CommandLevel {
            level,
            id,
            dimension: dimensions.name_or_overworld(id).to_owned(),
            frame,
            behind: self.behind,
        };
        f(&mut PluginWorld(&mut level, frame));
        true
    }
}
