//! `PUSHED_ON_SERVER` and `PUSHED_ON_CLIENT`: each plugin's own say on whether a player is pushed
//! away from others, and what all of them and `COLLIDABLE` come to. The says are kept with the
//! player's presence, as those on whom it sees.

use std::sync::Arc;

use soulshale_abi::entities::prop;
use soulshale_abi::{Value, status};
use soulshale_game::presence::PushSide;
use soulshale_plugin_host::api::{calling_build_stopped, calling_plugin_number};
use soulshale_server_state::player_list::{PushedAgain, Uuid};

use super::entity_gaps::{boolean, flag};
use super::player_props::any_entity;
use super::{PluginFrame, PluginWorld, ReadWorld};

type Result<T> = std::result::Result<T, i32>;

/// The side of one of this module's properties, and whether it is the result of all.
fn side(p: u32) -> Option<(PushSide, bool)> {
    Some(match p {
        prop::PUSHED_ON_SERVER => (PushSide::Server, false),
        prop::PUSHED_ON_CLIENT => (PushSide::Client, false),
        prop::PUSHED_ON_SERVER_NOW => (PushSide::Server, true),
        prop::PUSHED_ON_CLIENT_NOW => (PushSide::Client, true),
        _ => return None,
    })
}

pub(super) fn ours(p: u32) -> bool {
    side(p).is_some()
}

/// One of this module's properties; `INVALID_ARGUMENT` for anything but a player.
pub(super) fn get(w: &impl ReadWorld, entity: u128, p: u32) -> Result<Value> {
    let (side, all) = side(p).ok_or(status::INVALID_ARGUMENT)?;
    let ents = w.entities()?;
    let id = any_entity(ents, entity)?;
    let presence = (ents.player_by_uuid(entity))
        .and_then(|_| ents.elsewhere.presence(entity))
        .ok_or(status::INVALID_ARGUMENT)?;
    if !all {
        return Ok(flag(presence.says_pushed(side, calling_plugin_number())));
    }
    let collides = side == PushSide::Client || ents.paper(id).is_none_or(|p| p.collidable);
    Ok(flag(collides && presence.pushed(side)))
}

/// The calling plugin's say; the results are read only.
pub(super) fn set(w: &mut PluginWorld<'_>, entity: u128, p: u32, v: &Value) -> Result<()> {
    let Some((side, false)) = side(p) else {
        return Err(status::INVALID_ARGUMENT);
    };
    let pushed = boolean(v)?;
    any_entity(w.0.entities(), entity)?;
    let id = (w.0.entities().player_by_uuid(entity)).ok_or(status::INVALID_ARGUMENT)?;
    let plugin = calling_plugin_number();
    let (name, sink, presence) = (w.1.parts().roster.players)
        .with(Uuid(entity), |p| {
            // Under the list's lock: a plugin that stops after this look takes its say back
            // (`plugin_disabled`).
            if !calling_build_stopped() {
                p.presence.say_pushed(side, plugin, pushed);
            }
            let (sink, presence) = (Arc::clone(&p.sink), Arc::clone(&p.presence));
            (p.name.clone(), sink, presence)
        })
        .ok_or(status::INVALID_ARGUMENT)?;
    match side {
        PushSide::Server => w.0.entities_mut().read_pushing(id, &presence),
        PushSide::Client => {
            super::client_views::set_pushed(w.1, (entity, &name), sink.as_ref(), &presence);
        }
    }
    Ok(())
}

/// A disabled plugin's says go: players only it kept from being pushed are pushed again.
pub(super) fn plugin_disabled(global: &dyn PluginFrame, plugin: u32) {
    let parts = global.parts();
    let players = &parts.roster.players;
    for again in players.withdraw_pushing(plugin, &parts.roster.logins) {
        let PushedAgain {
            player,
            name,
            sink,
            presence,
        } = again;
        super::client_views::set_pushed(global, (player.0, &name), sink.as_ref(), &presence);
        // One on its way to another world reads it when it lands.
        let Some(world) = players.world_of(player) else {
            continue;
        };
        global.run_in_world(world, move |w| {
            let entities = w.entities_mut();
            if let Some(id) = entities.player_by_uuid(player.0) {
                entities.read_pushing(id, &presence);
            }
        });
    }
}
