//! The links of an entity's tick beyond its reach: the other ends its tick may read or write
//! wherever they are (an owner, a target, a trading partner, a container). The lane planner
//! puts both ends of every link into the same component, so that a lane holds what its
//! entities' ticks touch (`docs/architecture/entity-lanes.md`).

use soulshale_base::BlockPos;
use soulshale_world::entity::EntityId;

use super::Entities;
use crate::menu::container::Storage;
use crate::mob::brain::{GlobalPos, MemValue};

/// The other end of a link ([`Entities::lane_links`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneLink {
    /// An entity of the world.
    Entity(EntityId),
    /// An entity by UUID: one of the world, a player of another world or nobody.
    Uuid(u128),
    /// A block of the world (a player's open container, a remembered POI).
    Block(BlockPos),
    /// Something of another world (a POI a mob remembers there): the main lane's.
    Elsewhere,
}

impl Entities {
    /// Adds to `out` the links of entity `id`'s tick:
    ///
    /// - owners: of pets (`TamableAnimal.owner`), projectiles, pearls and fishing hooks, primed
    ///   TNT and clouds; the love cause of breeding animals (it gets the statistic);
    /// - targets a tick follows wherever they are: the player that hurt a mob within its
    ///   memory (`lastHurtByPlayer`), a mob's target, the entity it last hurt and the one that
    ///   last hurt it, the cause of its last damage, a neutral mob's anger target, a shulker
    ///   bullet's target, a hooked entity, the entity a firework rocket is attached to;
    /// - a merchant's trading player;
    /// - what a mob remembers ([`crate::mob::brain`]): positions (a villager's home, job site and
    ///   meeting point, an allay's note block) and entities or UUIDs (an allay's liked player,
    ///   the entity it is angry at); a bee's hive and flower;
    /// - the lodestones a mob's compasses track (its equipment tick reads their blocks);
    /// - a player's open container: its block or container entity;
    /// - the vehicle an entity rides and the holder of its leash.
    ///
    /// `dimension` is the world's: a remembered position elsewhere is [`LaneLink::Elsewhere`].
    ///
    /// NPCs and plugin goals link through state only the main lane holds
    /// ([`Entities::linked_entities`]).
    pub fn lane_links(&self, id: EntityId, dimension: &str, out: &mut Vec<LaneLink>) {
        out.extend(self.vehicle_of(id).map(LaneLink::Entity));
        out.extend(self.leash_holder(id).map(LaneLink::Entity));
        if let Some(m) = self.mob(id) {
            out.extend(m.owner.map(LaneLink::Uuid));
            out.extend(m.love_cause.map(LaneLink::Uuid));
            out.extend(m.anger_target.map(LaneLink::Uuid));
            if m.last_hurt_by_player_time > 0 {
                out.extend(m.last_hurt_by_player.map(LaneLink::Entity));
            }
            // Checked for being alive wherever they are (`LivingEntity.baseTick`), and the
            // target by the target goals.
            out.extend(
                [
                    m.target,
                    m.last_hurt_mob,
                    m.last_hurt_by_mob,
                    m.last_damage_cause,
                ]
                .into_iter()
                .flatten()
                .map(LaneLink::Entity),
            );
            let village = crate::mob::fam::village::state(m);
            out.extend(village.merchant.trading_player.map(LaneLink::Entity));
            let wildlife = crate::mob::fam::wildlife::st(m);
            out.extend(wildlife.hive_pos.map(LaneLink::Block));
            out.extend(wildlife.flower_pos.map(LaneLink::Block));
            // `CompassItem.inventoryTick` of the equipment reads the tracked lodestone's block.
            out.extend(crate::carried::mob_compass_targets(m, dimension).map(LaneLink::Block));
            if let Some(brain) = &m.brain {
                for value in brain.slots.iter().filter_map(|s| s.value.as_ref()) {
                    memory_links(value, dimension, out);
                }
            }
        } else if let Some(d) = self.missile(id) {
            push_owner(out, d.owner, d.owner_uuid);
            push_owner(out, d.target, d.target_uuid);
            if let Some(bobber) = &d.bobber {
                out.extend(bobber.hooked.map(LaneLink::Entity));
            }
        } else if let Some(d) = self.arrow(id) {
            push_owner(out, d.owner, d.owner_uuid);
        } else if let Some(d) = self.special(id) {
            if let crate::mob::boss::special::SpecialData::ThrownPotion(p) = d {
                push_owner(out, p.owner, p.owner_uuid);
            }
        } else if let Some(d) = self.cloud(id) {
            out.extend(d.owner.map(LaneLink::Entity));
        } else if let Some(d) = self.primed_tnt(id) {
            out.extend(d.owner.map(LaneLink::Entity));
        } else if let Some(p) = self.player(id)
            && let Some(menu) = &p.inventory.container
        {
            container_links(menu.pos, &menu.storage, out);
        }
    }
}

/// The links of a remembered value: positions, entities and UUIDs. Lists of what a sensor
/// saw are no links: sensors only see within the mob's reach.
fn memory_links(value: &MemValue, dimension: &str, out: &mut Vec<LaneLink>) {
    let global = |g: &GlobalPos| {
        if &*g.dimension == dimension {
            LaneLink::Block(g.pos)
        } else {
            LaneLink::Elsewhere
        }
    };
    match value {
        MemValue::Entity(e) => out.push(LaneLink::Entity(*e)),
        MemValue::Uuid(u) => out.push(LaneLink::Uuid(*u)),
        MemValue::Uuids(us) => out.extend(us.iter().map(|&u| LaneLink::Uuid(u))),
        MemValue::Pos(p) => out.push(LaneLink::Block(*p)),
        MemValue::GlobalPos(g) => out.push(global(g)),
        MemValue::GlobalPositions(gs) => out.extend(gs.iter().map(global)),
        _ => {}
    }
}

/// An owner or target: the entity while it is loaded, else its UUID.
fn push_owner(out: &mut Vec<LaneLink>, entity: Option<EntityId>, uuid: Option<u128>) {
    match (entity, uuid) {
        (Some(id), _) => out.push(LaneLink::Entity(id)),
        (None, Some(uuid)) => out.push(LaneLink::Uuid(uuid)),
        (None, None) => {}
    }
}

/// The links of an open container menu: the block it was opened at and what holds its slots.
fn container_links(pos: BlockPos, storage: &Storage, out: &mut Vec<LaneLink>) {
    out.push(LaneLink::Block(pos));
    match *storage {
        Storage::Block(at) | Storage::Ender(at) => out.push(LaneLink::Block(at)),
        Storage::Double(a, b) => out.extend([LaneLink::Block(a), LaneLink::Block(b)]),
        Storage::Entity(e) | Storage::Merchant(e) | Storage::Mount(e) => {
            out.push(LaneLink::Entity(e));
        }
        Storage::Local => {}
    }
}
