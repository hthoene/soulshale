//! The data pack functions of a tick with the worlds side by side: before the worlds tick, with
//! every world at hand, where Vanilla runs them. Functions share storages and scores and reach
//! every world, so beside a ticking world they would read and write what is not theirs.

use std::sync::Arc;

use soulshale_plugin_host::GlobalWorlds as _;

use super::world_thread::{TickTimes, WorldMsg};
use super::{Server, Worlds, lent};
use crate::world::idle::with_registered;
use crate::world::{WorldId, WorldTask};

impl Server {
    /// When functions are due (`#minecraft:tick`, `#minecraft:load`, `/schedule`): every world
    /// handles its players' input on its thread, as Vanilla handles the packets before the
    /// functions, then lends itself. What a command among it does in another world is done first: a
    /// function must not find there what the command already took. Then the overworld's tick runs here up to the scheduled
    /// functions ([`ServerWorld::functions_ahead`]). Its thread takes it on from there. Worlds
    /// that tick one after another do this in the overworld's tick.
    ///
    /// [`ServerWorld::functions_ahead`]: crate::world::ServerWorld::functions_ahead
    pub(super) fn functions_ahead(
        &mut self,
        times: TickTimes,
        outboxes: &mut [Vec<(WorldId, WorldTask)>],
    ) {
        let Worlds::Parallel(threads) = &self.worlds else {
            return;
        };
        let now = times.packet_time.saturating_add(1);
        if !times.runs_normally || !self.global.systems.game.functions_due(now) {
            return;
        }
        for thread in threads.iter().flatten().filter(|t| !t.is_parked()) {
            let _ = thread.sender.send(WorldMsg::Input(times));
        }
        let global = Arc::clone(&self.global);
        let frame = Arc::clone(&self.frame);
        let compute = self.compute.clone();
        let mut worlds = lent::LentWorlds::new(self);
        worlds.lend();
        worlds.run_held_commands();
        if let Some((overworld, others)) = worlds.overworld_and_others()
            && let Some(outbox) = outboxes.first_mut()
        {
            let ctx = times.context(WorldId(0), (&compute, &global, &frame), outbox);
            let mut ctx = ctx.with_others(&others);
            with_registered(&others, || overworld.functions_ahead(&mut ctx));
        }
    }
}
