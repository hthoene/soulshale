//! How an entity on a player's shoulder comes back into the world
//! ([`crate::state::survival::shoulder::Shoulders`]).

use soulshale_base::Vec3;
use soulshale_base::random::RandomSource;
use soulshale_nbt::Compound;
use soulshale_world::entity::NetworkIds;

use crate::state::Entities;

/// `ServerPlayer.respawnEntityOnShoulder`: the entity on the left or right shoulder of `player`
/// (a UUID) comes into the world at `pos`, owned by the player, and leaves the shoulder. Returns
/// its UUID. It stays on the shoulder as it is when it is not added: a handler cancelled its
/// spawn, its UUID is in the world already, or the player is not here any more.
pub fn release_shoulder(
    seeds: &crate::seeds::Seeds,
    level: Option<&crate::state::Level>,
    ents: &mut Entities,
    network_ids: &NetworkIds,
    (player, left): (u128, bool),
    pos: Vec3,
) -> Option<u128> {
    let id = ents.player_by_uuid(player)?;
    let tag = ents.player_mut(id)?.survival.shoulders.side_mut(left);
    if tag.is_empty() {
        return None;
    }
    let tag = tag.clone();
    let seed = seeds.with_entity_random(RandomSource::next_long);
    let mut loaded = super::load_mob(&tag, seed, &ents.limits)?;
    if ents.store.by_uuid(loaded.uuid).is_some() {
        return None;
    }
    loaded.data.owner = Some(player);
    let (uuid, rot) = (loaded.uuid, loaded.rot);
    let new = super::spawn(level, ents, network_ids, uuid, pos, rot, loaded.data);
    if let Some(mut e) = ents.store.get_mut(new) {
        e.set_velocity(loaded.velocity);
    }
    let reason = crate::hooks::codes::spawn_reason::SHOULDER;
    if !ents.spawned(level, new, reason, player) || ents.store.get(new).is_none() {
        return None;
    }
    // A player that a handler took away has the entity with it.
    let Some((mut entity, data)) = ents
        .player_by_uuid(player)
        .and_then(|id| ents.player_entity_mut(id))
    else {
        ents.despawn(new);
        return None;
    };
    *data.survival.shoulders.side_mut(left) = Compound::new();
    entity.mark_data_dirty();
    Some(uuid)
}
