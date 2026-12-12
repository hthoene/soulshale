//! The links of an entity's tick beyond its reach: the other ends its tick may read or write
//! wherever they are (an owner, a target, a trading partner, a container). The lane planner
//! puts both ends of every link into the same component, so that a lane holds what its
//! entities' ticks touch (`docs/architecture/entity-lanes.md`).

use soulshale_base::BlockPos;
use soulshale_world::entity::EntityId;

use super::Entities;
use crate::menu::container::Storage;

/// The other end of a link ([`Entities::lane_links`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneLink {
    /// An entity of the world.
    Entity(EntityId),
    /// An entity by UUID: one of the world, a player of another world or nobody.
    Uuid(u128),
    /// A block (a player's open container).
    Block(BlockPos),
}

impl Entities {
    /// Adds to `out` the links of entity `id`'s tick:
    ///
    /// - owners: of pets (`TamableAnimal.owner`), projectiles, pearls and fishing hooks, primed
    ///   TNT and clouds; the love cause of breeding animals (it gets the statistic);
    /// - targets a tick follows wherever they are: the player that hurt a mob within its
    ///   memory (`lastHurtByPlayer`), a neutral mob's anger target, a shulker bullet's target,
    ///   a hooked entity, the entity a firework rocket is attached to;
    /// - a merchant's trading player;
    /// - a player's open container: its block or container entity.
    ///
    /// Riders, leashes, NPCs and plugin goals link through state only the main lane holds
    /// ([`Entities::linked_entities`]).
    pub fn lane_links(&self, id: EntityId, out: &mut Vec<LaneLink>) {
        if let Some(m) = self.mob(id) {
            out.extend(m.owner.map(LaneLink::Uuid));
            out.extend(m.love_cause.map(LaneLink::Uuid));
            out.extend(m.anger_target.map(LaneLink::Uuid));
            if m.last_hurt_by_player_time > 0 {
                out.extend(m.last_hurt_by_player.map(LaneLink::Entity));
            }
            let village = crate::mob::fam::village::state(m);
            out.extend(village.merchant.trading_player.map(LaneLink::Entity));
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
