//! The kind data and side state of the entities ([`KindData`]).

use crate::mob_kind::is_mob_kind;
use crate::state::entities::{EntityExtra, FallingBlockData, KnotData, PrimedTntData};
use crate::state::experience_orb::ExperienceOrbData;
use crate::state::item_entity::ItemData;
use crate::state::mob::boss::special::{SpecialData, is_special_kind};
use crate::state::mob::projectile::ArrowData;
use crate::state::{MobData, PlayerData};
use soulshale_base::BlockPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_data::block::BlockState;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::{Dense, EntityId};

/// Calls `$m!` with every kind store as `Variant => field`, in the order kinds are matched
/// ([`KindStore::of`]).
macro_rules! kind_stores {
    ($m:ident) => {
        $m!(
            Players => players,
            Items => items,
            FallingBlocks => falling_blocks,
            Arrows => arrows,
            Mobs => mobs,
            Missiles => missiles,
            Clouds => clouds,
            Specials => specials,
            Tnts => primed_tnts,
            Orbs => experience_orbs,
            Boats => boats,
            Knots => knots,
            Minecarts => minecarts,
            Bolts => bolts,
            Decor => decor
        )
    };
}

/// The kind stores and the side state of the entities of [`super::Entities`]: everything of an
/// entity besides its core columns. Side maps are keyed by the entity and hold only the
/// entities that have such state.
#[derive(Debug, Default)]
pub struct KindData {
    /// Player kind data.
    pub players: Dense<PlayerData>,
    /// Item entity kind data.
    pub items: Dense<ItemData>,
    /// Falling block kind data.
    pub falling_blocks: Dense<FallingBlockData>,
    /// Mob kind data (every type with a [`crate::mob::Kind`]).
    pub mobs: Dense<MobData>,
    /// Arrow kind data.
    pub arrows: Dense<ArrowData>,
    /// Primed TNT kind data.
    pub primed_tnts: Dense<PrimedTntData>,
    /// Area effect cloud kind data.
    pub clouds: Dense<crate::state::effect::cloud::CloudData>,
    /// Experience orb kind data.
    pub experience_orbs: Dense<ExperienceOrbData>,
    /// Kind data of the bosses' non-living entities (skulls, crystals, fireballs).
    pub specials: Dense<SpecialData>,
    /// Boat kind data (every type of [`crate::vehicle::BoatKind`]).
    pub boats: Dense<crate::state::vehicle::BoatData>,
    /// Leash knot kind data.
    pub knots: Dense<KnotData>,
    /// Projectile kind data besides arrows (every type of [`crate::mob::missile::MissileKind`]).
    pub missiles: Dense<crate::state::mob::missile::MissileData>,
    /// Minecart kind data (every type of [`crate::minecart::MinecartKind`]).
    pub minecarts: Dense<crate::state::minecart::MinecartData>,
    /// Lightning bolt kind data.
    pub bolts: Dense<crate::state::lightning::LightningData>,
    /// Decoration kind data: item frames, paintings, cushions, markers, interactions and
    /// displays (see [`crate::decoration`]).
    pub decor: Dense<crate::state::decoration::Decor>,
    /// Entity tags (`Entity.tags`) of the entities that have any.
    pub(crate) tags:
        crate::state::cut::TrackedMap<EntityId, Vec<String>, soulshale_base::hash::FxBuildHasher>,
    /// Plugins' persistent data (`BukkitValues`, as Paper saves it) of the entities that have
    /// any.
    pub(crate) persistent: crate::state::cut::TrackedMap<EntityId, soulshale_nbt::Compound>,
    /// The keys Paper, Spigot and Bukkit add to saved entities
    /// ([`super::foreign_entity_key`]) of the entities loaded with any: kept as they are and
    /// saved again.
    pub(crate) foreign: crate::state::cut::TrackedMap<EntityId, soulshale_nbt::Compound>,
    /// The Paper state of the entities a plugin changed ([`super::Entities::paper`]); empty
    /// in a world without any.
    pub(crate) paper: crate::state::cut::TrackedMap<
        EntityId,
        crate::state::plugin_state::entity::PaperState,
        soulshale_base::hash::FxBuildHasher,
    >,
    /// Why and where entities were added while plugins were loaded
    /// ([`super::Entities::spawn_info`]); empty in a world without plugins.
    pub(crate) spawn_info: FxHashMap<EntityId, crate::state::plugin_state::extra::SpawnInfo>,
    /// Why experience orbs were added while plugins were loaded
    /// ([`super::Entities::orb_cause`]); empty in a world without plugins.
    pub(crate) orb_info: FxHashMap<EntityId, crate::output::OrbCause>,
    /// `DATA_ARROW_COUNT_ID` and `removeArrowTime` of the mobs with arrows stuck in them
    /// (players keep theirs in their survival state).
    pub stuck_arrows: FxHashMap<EntityId, crate::state::mob::projectile::StuckArrows>,
    /// The combat trackers of the mobs that took damage (players keep theirs in their
    /// survival state; `recheckStatus` runs when one is recorded to or read).
    pub combat: FxHashMap<EntityId, crate::state::survival::combat::CombatTracker>,
    /// Rare `Entity` and `Mob` NBT state of the entities that have any.
    pub(crate) extras:
        crate::state::cut::TrackedMap<EntityId, EntityExtra, soulshale_base::hash::FxBuildHasher>,
    /// `LeashData.angularMomentum` of the leashed entities.
    pub leash_momentum: FxHashMap<EntityId, f64>,
    /// The portal state (`portalProcess`, `portalCooldown`) of the entities besides players
    /// that are in a portal or cool down after one; players keep theirs in their data.
    pub portals: FxHashMap<EntityId, crate::state::portal::PortalState>,
    /// `remainingFireTicks` of the entities whose kind has no field for it, where it is not the
    /// kind's usual one ([`crate::entity_fire`]).
    pub(crate) fires: FxHashMap<EntityId, i32>,
    /// The mobs a plugin gave other ticks of invulnerability after a full hit than Vanilla's
    /// 20 (`LivingEntity.setMaximumNoDamageTicks`; not saved).
    pub max_damage_cooldown: FxHashMap<EntityId, i32>,
    /// The attributes plugins gave mobs and players beyond their type's
    /// (`Attributable.registerAttribute`; not saved).
    pub registered_attributes:
        FxHashMap<EntityId, Vec<soulshale_item::effect::attribute::Attribute>>,
    /// The equipment of the mobs that held any when a plugin listening to
    /// `EQUIPMENT_CHANGE` last saw them (`lastEquipmentItems`, by `EquipmentSlot` ordinal):
    /// empty while no plugin listens ([`crate::mob::equipment::changed_event`]).
    pub equipment_seen: FxHashMap<EntityId, Box<[crate::item::ItemStack; 8]>>,
    /// The mobs given a path since they last had none or finished one
    /// (`ServerLevel.navigatingMobs` narrowed to those that can react): a block shape change
    /// looks at these only ([`crate::mob::nav::block_shape_changed`]), which also drops those
    /// whose path is gone or done.
    pub(crate) pathing: FxHashSet<EntityId>,
    /// The item entities brains remember, with those mobs: their memories keep the item's final
    /// position when it leaves the world, as Vanilla's keep the removed `ItemEntity`.
    pub(crate) wanted_items: FxHashMap<EntityId, Vec<EntityId>>,
    /// The block that mobs and players still take for the one at their feet although it was
    /// replaced since their last tick (`Entity.inBlockState`): only where one of the two decides
    /// about climbing ([`Entities::note_replaced_feet`](crate::state::Entities)).
    pub(crate) replaced_feet: FxHashMap<EntityId, (BlockPos, BlockState)>,
}

/// The kind stores: one per group of kinds with own data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KindStore {
    Players,
    Items,
    FallingBlocks,
    Arrows,
    Mobs,
    Missiles,
    Clouds,
    Specials,
    Tnts,
    Orbs,
    Boats,
    Knots,
    Minecarts,
    Bolts,
    Decor,
}

impl KindStore {
    /// The kind store of `kind`; `None` for kinds without own data.
    pub(crate) fn of(kind: EntityTypeId) -> Option<KindStore> {
        Some(if kind == ids::PLAYER {
            KindStore::Players
        } else if kind == ids::ITEM {
            KindStore::Items
        } else if kind == ids::FALLING_BLOCK {
            KindStore::FallingBlocks
        } else if crate::state::mob::projectile::is_arrow_kind(kind) {
            KindStore::Arrows
        } else if is_mob_kind(kind) {
            KindStore::Mobs
        } else if crate::state::mob::missile::is_missile_kind(kind) {
            KindStore::Missiles
        } else if kind == ids::AREA_EFFECT_CLOUD {
            KindStore::Clouds
        } else if is_special_kind(kind) {
            KindStore::Specials
        } else if kind == ids::TNT {
            KindStore::Tnts
        } else if kind == ids::EXPERIENCE_ORB {
            KindStore::Orbs
        } else if crate::state::vehicle::BoatKind::of(kind).is_some() {
            KindStore::Boats
        } else if kind == ids::LEASH_KNOT {
            KindStore::Knots
        } else if crate::state::minecart::MinecartKind::of(kind).is_some() {
            KindStore::Minecarts
        } else if kind == ids::LIGHTNING_BOLT {
            KindStore::Bolts
        } else if crate::state::decoration::is_decor_kind(kind) {
            KindStore::Decor
        } else {
            return None;
        })
    }
}

impl KindData {
    /// Removes a kind store row; returns the entity that moved into it.
    pub(crate) fn remove_kind_row(&mut self, kind: EntityTypeId, row: u32) -> Option<EntityId> {
        let store = KindStore::of(kind)?;
        macro_rules! remove {
            ($($v:ident => $f:ident),*) => {
                match store {
                    $(KindStore::$v => self.$f.swap_remove(row).and_then(|(_, moved)| moved),)*
                }
            };
        }
        kind_stores!(remove)
    }

    /// Drops the side state of a removed entity.
    pub(crate) fn forget(&mut self, id: EntityId) {
        if !self.portals.is_empty() {
            self.portals.remove(&id);
        }
        if !self.fires.is_empty() {
            self.fires.remove(&id);
        }
        if !self.max_damage_cooldown.is_empty() {
            self.max_damage_cooldown.remove(&id);
        }
        if !self.equipment_seen.is_empty() {
            self.equipment_seen.remove(&id);
        }
        if !self.registered_attributes.is_empty() {
            self.registered_attributes.remove(&id);
        }
        self.forget_player(id);
        if !self.combat.is_empty() {
            self.combat.remove(&id);
        }
        if !self.pathing.is_empty() {
            self.pathing.remove(&id);
        }
        if !self.replaced_feet.is_empty() {
            self.replaced_feet.remove(&id);
        }
    }

    /// Drops the side state a removed player has.
    pub(crate) fn forget_player(&mut self, id: EntityId) {
        self.tags.forget(&id);
        self.persistent.forget(&id);
        self.foreign.forget(&id);
        self.paper.forget(&id);
        if !self.spawn_info.is_empty() {
            self.spawn_info.remove(&id);
        }
        if !self.orb_info.is_empty() {
            self.orb_info.remove(&id);
        }
        self.extras.forget(&id);
        if !self.stuck_arrows.is_empty() {
            self.stuck_arrows.remove(&id);
        }
    }
}
