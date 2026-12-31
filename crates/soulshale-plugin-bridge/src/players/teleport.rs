//! `players.move_to`: a plugin's teleport of a player to a place in any world.

use std::sync::Arc;

use soulshale_abi::{Location, Uuid};
use soulshale_base::Vec3;
use soulshale_plugin_host::api::{Caller, Error, LaterCall, Result};

use crate::Services;

/// Queues the teleport where the player is.
pub(super) fn move_to(
    services: &Services,
    caller: Caller<'_>,
    player: Uuid,
    to: &Location,
) -> Result<()> {
    let pos = Vec3::new(to.pos.x, to.pos.y, to.pos.z);
    let finite = [pos.x, pos.y, pos.z].iter().all(|v| v.is_finite());
    if !finite || !to.yaw.is_finite() || !to.pitch.is_finite() {
        return Err(Error::invalid("the location is not finite"));
    }
    let global = services.live()?;
    let from = services.with_entry(player, |p| p.world)?;
    let dest = soulshale_command_exec::exec::plugin_world(&global.parts(), to.world.index)
        .ok_or_else(|| Error::invalid("unknown world"))?;
    if !soulshale_command_exec::exec::in_spawnable_bounds(pos) {
        return Err(Error::invalid("the position is outside the world"));
    }
    let player = player.to_u128();
    let cause = soulshale_abi::events::teleport_cause::PLUGIN;
    let (g, rotation) = (Arc::clone(&global), (to.yaw, to.pitch));
    let generation = to.world.generation;
    if g.parts().world.dimensions.generation(dest) != Some(generation) {
        return Err(Error::invalid("stale destination"));
    }
    // The player does not leave before, and one that changed worlds first is followed.
    let frame: Arc<dyn soulshale_command_exec::CommandFrame> = services.live()?.arc();
    let change = move |w: &mut dyn soulshale_command_exec::WorldPorts| {
        if g.parts().world.dimensions.generation(dest) != Some(generation) {
            return;
        }
        let frame = w.frame().arc();
        if dest != w.id() {
            w.teleport_to_world(player, dest, pos, Some(rotation), 0, Some(cause), None);
            return;
        }
        let entities = w.entities();
        let target = soulshale_command_exec::find_uuid(entities, player)
            .and_then(|id| soulshale_command_exec::local_target(entities, dest, id));
        if let Some(target) = target {
            let _ = soulshale_command_exec::exec::teleport_local(
                w.level_mut(),
                &g.parts(),
                &*frame,
                &target,
                pos,
                0,
                rotation.0,
                rotation.1,
                cause,
                None,
            );
        }
    };
    // The events of the teleport are the plugin's own.
    let go = || frame.change_in_world(from, player, change);
    match LaterCall::of(&caller) {
        Some(call) => call.run(go),
        None => go(),
    };
    Ok(())
}
