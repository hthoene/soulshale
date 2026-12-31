//! Access to the data of [`Entities`]: kind data by id, sweeps over a kind, and lending the
//! players' data out.

use soulshale_base::hash::FxHashMap;
use soulshale_base::{Aabb, BlockPos};
use soulshale_data::block::BlockState;
use soulshale_data::entity::ids;
use soulshale_world::entity::{Dense, EntityId, EntityStore};

use super::kinds::KindData;
use super::{Entities, FallingBlockData, KnotData, PrimedTntData};
use crate::mob_kind::is_mob_kind;
use crate::state::experience_orb::ExperienceOrbData;
use crate::state::item_entity::ItemData;
use crate::state::mob::boss::special::{SpecialData, is_special_kind};
use crate::state::mob::projectile::ArrowData;
use crate::state::{MobData, PlayerData};

/// [`Entities::split_kinds`] with the world's indexes besides.
#[derive(Debug)]
pub struct SplitWorld<'a> {
    /// The store.
    pub store: &'a mut EntityStore,
    /// The kind data and side state.
    pub kinds: &'a mut KindData,
    /// [`Entities::players_by_uuid`].
    pub players_by_uuid: &'a mut FxHashMap<u128, EntityId>,
    /// [`Entities::by_network_id`].
    pub by_network_id: &'a mut FxHashMap<i32, EntityId>,
    /// [`Entities::poi`].
    pub poi: &'a mut crate::poi::PoiManager,
    /// [`Entities::raids`].
    pub raids: &'a mut crate::state::raid::Raids,
}

/// A player's data out of its level ([`Entities::take_player`]).
#[derive(Debug)]
pub struct TakenPlayer {
    /// The data.
    pub data: PlayerData,
    id: EntityId,
    row: u32,
    moved: Option<EntityId>,
}

impl Entities {
    /// The falling block data of an entity.
    #[inline]
    pub fn falling_block(&self, id: EntityId) -> Option<&FallingBlockData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::FALLING_BLOCK)
            .then(|| self.kinds.falling_blocks.get(loc.kind_row))
            .flatten()
    }

    /// The falling block data of an entity, mutably.
    #[inline]
    pub fn falling_block_mut(&mut self, id: EntityId) -> Option<&mut FallingBlockData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::FALLING_BLOCK {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.falling_blocks.get_mut(row)
    }

    /// The missile data of an entity.
    #[inline]
    pub fn missile(&self, id: EntityId) -> Option<&crate::state::mob::missile::MissileData> {
        let loc = self.store.loc(id)?;
        if !crate::state::mob::missile::is_missile_kind(loc.kind) {
            return None;
        }
        self.kinds.missiles.get(loc.kind_row)
    }

    /// The missile data of an entity, mutably.
    #[inline]
    pub fn missile_mut(
        &mut self,
        id: EntityId,
    ) -> Option<&mut crate::state::mob::missile::MissileData> {
        let loc = self.store.loc(id)?;
        if !crate::state::mob::missile::is_missile_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.missiles.get_mut(row)
    }

    /// The special data of an entity.
    #[inline]
    pub fn special(&self, id: EntityId) -> Option<&SpecialData> {
        let loc = self.store.loc(id)?;
        if !is_special_kind(loc.kind) {
            return None;
        }
        self.kinds.specials.get(loc.kind_row)
    }

    /// The special data of an entity, mutably.
    #[inline]
    pub fn special_mut(&mut self, id: EntityId) -> Option<&mut SpecialData> {
        let loc = self.store.loc(id)?;
        if !is_special_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.specials.get_mut(row)
    }

    /// The active effects of a living entity (player or mob), mutably (`removeEffect`,
    /// `removeAllEffects`); the packets and attributes follow with the entity's next tick.
    #[inline]
    pub fn effects_mut(
        &mut self,
        id: EntityId,
    ) -> Option<&mut crate::state::effect::active::ActiveEffects> {
        if self.mob(id).is_some() {
            return self.mob_mut(id).map(|m| &mut m.effects);
        }
        self.player_mut(id).map(|p| &mut p.survival.effects)
    }

    /// The active effects of a living entity (player or mob).
    #[inline]
    pub fn effects(&self, id: EntityId) -> Option<&crate::state::effect::active::ActiveEffects> {
        if let Some(m) = self.mob(id) {
            return Some(&m.effects);
        }
        self.player(id).map(|p| &p.survival.effects)
    }

    /// Whether a living entity has active effects.
    pub fn has_effects(&self, id: EntityId) -> bool {
        self.effects(id).is_some_and(|e| !e.is_empty())
    }

    /// The mob data of an entity.
    #[inline]
    pub fn mob(&self, id: EntityId) -> Option<&MobData> {
        let loc = self.store.loc(id)?;
        if !is_mob_kind(loc.kind) {
            return None;
        }
        self.kinds.mobs.get(loc.kind_row)
    }

    /// The mob data of an entity, mutably.
    #[inline]
    pub fn mob_mut(&mut self, id: EntityId) -> Option<&mut MobData> {
        let loc = self.store.loc(id)?;
        if !is_mob_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.mobs.get_mut(row)
    }

    /// The arrow data of an entity.
    #[inline]
    pub fn arrow(&self, id: EntityId) -> Option<&ArrowData> {
        let loc = self.store.loc(id)?;
        crate::state::mob::projectile::is_arrow_kind(loc.kind)
            .then(|| self.kinds.arrows.get(loc.kind_row))
            .flatten()
    }

    /// The arrow data of an entity, mutably.
    #[inline]
    pub fn arrow_mut(&mut self, id: EntityId) -> Option<&mut ArrowData> {
        let loc = self.store.loc(id)?;
        if !crate::state::mob::projectile::is_arrow_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.arrows.get_mut(row)
    }

    /// The entity with a network id: mobs, players, boats, minecarts and leash knots.
    pub fn by_network_id(&self, network_id: i32) -> Option<EntityId> {
        self.by_network_id
            .get(&network_id)
            .copied()
            .filter(|&id| self.store.contains(id))
    }

    /// The entity of the world with a network id, whatever it is: those [`Self::by_network_id`]
    /// does not know (items, arrows, experience orbs) are looked through one by one.
    pub fn any_by_network_id(&self, network_id: i32) -> Option<EntityId> {
        self.by_network_id(network_id).or_else(|| {
            let mut all = self.store.ids().filter_map(|id| self.store.get(id));
            all.find(|e| e.network_id().0 == network_id && !self.unadded.contains(&e.id()))
                .map(|e| e.id())
        })
    }

    /// The area effect cloud data of an entity.
    #[inline]
    pub fn cloud(&self, id: EntityId) -> Option<&crate::state::effect::cloud::CloudData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::AREA_EFFECT_CLOUD)
            .then(|| self.kinds.clouds.get(loc.kind_row))
            .flatten()
    }

    /// The area effect cloud data of an entity, mutably.
    #[inline]
    pub fn cloud_mut(
        &mut self,
        id: EntityId,
    ) -> Option<&mut crate::state::effect::cloud::CloudData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::AREA_EFFECT_CLOUD {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.clouds.get_mut(row)
    }

    /// The primed TNT data of an entity.
    #[inline]
    pub fn primed_tnt(&self, id: EntityId) -> Option<&PrimedTntData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::TNT)
            .then(|| self.kinds.primed_tnts.get(loc.kind_row))
            .flatten()
    }

    /// The primed TNT data of an entity, mutably.
    #[inline]
    pub fn primed_tnt_mut(&mut self, id: EntityId) -> Option<&mut PrimedTntData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::TNT {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.primed_tnts.get_mut(row)
    }

    /// The experience orb data of an entity.
    #[inline]
    pub fn experience_orb(&self, id: EntityId) -> Option<&ExperienceOrbData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::EXPERIENCE_ORB)
            .then(|| self.kinds.experience_orbs.get(loc.kind_row))
            .flatten()
    }

    /// The experience orb data of an entity, mutably.
    #[inline]
    pub fn experience_orb_mut(&mut self, id: EntityId) -> Option<&mut ExperienceOrbData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::EXPERIENCE_ORB {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.experience_orbs.get_mut(row)
    }

    /// The decoration data of an entity.
    #[inline]
    pub fn decor(&self, id: EntityId) -> Option<&crate::state::decoration::Decor> {
        let loc = self.store.loc(id)?;
        if !crate::state::decoration::is_decor_kind(loc.kind) {
            return None;
        }
        self.kinds.decor.get(loc.kind_row)
    }

    /// The decoration data of an entity, mutably.
    #[inline]
    pub fn decor_mut(&mut self, id: EntityId) -> Option<&mut crate::state::decoration::Decor> {
        let loc = self.store.loc(id)?;
        if !crate::state::decoration::is_decor_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.decor.get_mut(row)
    }

    /// The lightning bolt data of an entity.
    #[inline]
    pub fn bolt(&self, id: EntityId) -> Option<&crate::state::lightning::LightningData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LIGHTNING_BOLT {
            return None;
        }
        self.kinds.bolts.get(loc.kind_row)
    }

    /// The lightning bolt data of an entity, mutably.
    #[inline]
    pub fn bolt_mut(
        &mut self,
        id: EntityId,
    ) -> Option<&mut crate::state::lightning::LightningData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LIGHTNING_BOLT {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.bolts.get_mut(row)
    }

    /// The item data of an entity, `None` if it is no (live) item entity.
    #[inline]
    pub fn item(&self, id: EntityId) -> Option<&ItemData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::ITEM)
            .then(|| self.kinds.items.get(loc.kind_row))
            .flatten()
    }

    /// The item data of an entity, mutably.
    #[inline]
    pub fn item_mut(&mut self, id: EntityId) -> Option<&mut ItemData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::ITEM {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.items.get_mut(row)
    }

    /// The player entity with a UUID.
    pub fn player_by_uuid(&self, uuid: u128) -> Option<EntityId> {
        self.players_by_uuid
            .get(&uuid)
            .copied()
            .filter(|&id| self.store.contains(id))
    }

    /// The player data of an entity, `None` if it is no (live) player.
    #[inline]
    pub fn player(&self, id: EntityId) -> Option<&PlayerData> {
        player_in(&self.store, &self.kinds, id)
    }

    /// The player data of an entity, mutably.
    #[inline]
    pub fn player_mut(&mut self, id: EntityId) -> Option<&mut PlayerData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::PLAYER {
            return None;
        }
        self.kinds.players.get_mut(loc.kind_row)
    }

    /// The UUID and type of an entity that deals damage: one of the level, or the source of the
    /// explosion whose damage waits, also when it is gone.
    pub fn damager_ident(
        &self,
        id: EntityId,
    ) -> Option<(u128, soulshale_data::entity::EntityTypeId)> {
        match self.store.get(id) {
            Some(e) => Some((e.uuid(), e.kind())),
            None => self
                .exploded
                .filter(|&(source, ..)| source == id)
                .map(|(_, uuid, kind, _)| (uuid, kind)),
        }
    }

    /// The UUID of an entity that deals damage ([`Self::damager_ident`]).
    pub fn damager(&self, id: Option<EntityId>) -> Option<u128> {
        self.damager_ident(id?).map(|(uuid, _)| uuid)
    }

    /// The kind data and side state of all entities.
    #[inline]
    pub fn kinds(&self) -> &KindData {
        &self.kinds
    }

    /// The kind data and side state, if `id` is a live entity.
    #[inline]
    pub fn kinds_of(&self, id: EntityId) -> Option<&KindData> {
        self.store.contains(id).then_some(&self.kinds)
    }

    /// The kind data and side state, mutably, if `id` is a live entity.
    #[inline]
    pub fn kinds_of_mut(&mut self, id: EntityId) -> Option<&mut KindData> {
        self.store.contains(id).then_some(&mut self.kinds)
    }

    /// The row of player `id` in the player store ([`Entities::lend_players`]), which is also
    /// its index in [`Entities::all_players`] order; `None` for other entities.
    #[inline]
    pub fn player_row(&self, id: EntityId) -> Option<u32> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::PLAYER).then_some(loc.kind_row)
    }

    /// The player at `row` of the player store ([`Entities::player_row`]).
    pub fn player_at_row(&self, row: u32) -> Option<&PlayerData> {
        self.kinds.players.get(row)
    }

    /// The player at `row` of the player store, mutably.
    #[inline]
    pub fn player_at_row_mut(&mut self, row: u32) -> Option<&mut PlayerData> {
        self.kinds.players.get_mut(row)
    }

    /// Takes the player store out, to change some of it while the rest of the world is lent
    /// elsewhere; give it back with [`Entities::restore_players`].
    pub fn lend_players(&mut self) -> Dense<PlayerData> {
        std::mem::take(&mut self.kinds.players)
    }

    /// Puts the player store taken by [`Entities::lend_players`] back.
    pub fn restore_players(&mut self, players: Dense<PlayerData>) {
        self.kinds.players = players;
    }

    /// Takes the data of the player `id` out, to act with it while the other players stay in
    /// the level; give it back with [`Entities::return_player`]. Players taken one inside the
    /// other go back in the opposite order. `None` when its data is not here.
    pub fn take_player(&mut self, id: EntityId) -> Option<TakenPlayer> {
        let row = self.player_row(id)?;
        let (data, moved) = self.kinds.players.swap_remove(row)?;
        let last = u32::try_from(self.kinds.players.len()).unwrap_or(u32::MAX);
        if let Some(other) = moved {
            self.store.set_kind_row(other, row);
            self.store.set_kind_row(id, last);
        }
        Some(TakenPlayer {
            data,
            id,
            row,
            moved,
        })
    }

    /// Puts the data taken by [`Entities::take_player`] back, in the row order of before.
    pub fn return_player(&mut self, taken: TakenPlayer) {
        let TakenPlayer {
            data,
            id,
            row,
            moved,
        } = taken;
        self.kinds.players.restore_row(row, id, data);
        if let Some(other) = moved {
            let last = u32::try_from(self.kinds.players.len()).unwrap_or(u32::MAX);
            self.store.set_kind_row(other, last.saturating_sub(1));
            self.store.set_kind_row(id, row);
        }
    }

    /// The leash knot data of an entity.
    #[inline]
    pub fn knot(&self, id: EntityId) -> Option<&KnotData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LEASH_KNOT {
            return None;
        }
        self.kinds.knots.get(loc.kind_row)
    }

    /// The leash knot data of an entity, mutably.
    #[inline]
    pub fn knot_mut(&mut self, id: EntityId) -> Option<&mut KnotData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LEASH_KNOT {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.knots.get_mut(row)
    }

    /// The store and the kind data, borrowed apart (an entity and its kind data at once, or
    /// sweeps over a kind store that read the core columns too).
    #[inline]
    pub fn split_kinds(&mut self) -> (&mut EntityStore, &mut KindData) {
        (&mut self.store, &mut self.kinds)
    }

    /// A player entity and its player data at once; `None` for other entities.
    #[inline]
    pub fn player_entity_mut(
        &mut self,
        id: EntityId,
    ) -> Option<(soulshale_world::entity::EntityMut<'_>, &mut PlayerData)> {
        let entity = self.store.get_mut(id)?;
        if entity.as_ref().kind() != ids::PLAYER {
            return None;
        }
        let row = entity.as_ref().kind_row();
        Some((entity, self.kinds.players.get_mut(row)?))
    }

    /// A mob and its mob data at once; `None` for other entities.
    #[inline]
    pub fn mob_entity_mut(
        &mut self,
        id: EntityId,
    ) -> Option<(soulshale_world::entity::EntityMut<'_>, &mut MobData)> {
        let entity = self.store.get_mut(id)?;
        if !is_mob_kind(entity.as_ref().kind()) {
            return None;
        }
        let row = entity.as_ref().kind_row();
        Some((entity, self.kinds.mobs.get_mut(row)?))
    }

    /// [`Entities::split_kinds`] with the world's indexes besides; `None` if `id` is no live
    /// entity.
    #[inline]
    pub fn split_world(&mut self, id: EntityId) -> Option<SplitWorld<'_>> {
        if !self.store.contains(id) {
            return None;
        }
        Some(SplitWorld {
            store: &mut self.store,
            kinds: &mut self.kinds,
            players_by_uuid: &mut self.players_by_uuid,
            by_network_id: &mut self.by_network_id,
            poi: &mut self.poi,
            raids: &mut self.raids,
        })
    }

    /// Frees the spare capacity of the store and the kind stores (`release-when-empty`).
    pub fn shrink_to_fit(&mut self) {
        self.store.shrink_to_fit();
        let k = &mut self.kinds;
        k.mobs.shrink_to_fit();
        k.items.shrink_to_fit();
        k.players.shrink_to_fit();
        k.falling_blocks.shrink_to_fit();
        k.arrows.shrink_to_fit();
        k.primed_tnts.shrink_to_fit();
        k.stuck_arrows.shrink_to_fit();
        self.by_network_id.shrink_to_fit();
        self.seen_by.release_memory();
    }

    /// The specials (end crystals, eyes of ender, …) with their data.
    pub fn all_specials(&self) -> impl Iterator<Item = (EntityId, &SpecialData)> {
        self.kinds.specials.iter()
    }

    /// The missiles with their data.
    pub fn all_missiles(
        &self,
    ) -> impl Iterator<Item = (EntityId, &crate::state::mob::missile::MissileData)> {
        self.kinds.missiles.iter()
    }

    /// The players of the world with their data, in the order of the player store.
    pub fn all_players(&self) -> impl Iterator<Item = (EntityId, &PlayerData)> {
        self.kinds.players.iter()
    }

    /// The players of the world with their data, mutably.
    pub fn all_players_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut PlayerData)> {
        self.kinds.players.iter_mut()
    }

    /// Number of players of the world.
    pub fn player_count(&self) -> usize {
        self.kinds.players.len()
    }

    /// Whether the world has no players.
    pub fn no_players(&self) -> bool {
        self.player_count() == 0
    }

    /// The item entities with their data.
    pub fn all_items(&self) -> impl Iterator<Item = (EntityId, &ItemData)> {
        self.kinds.items.iter()
    }

    /// Number of item entities.
    pub fn item_count(&self) -> usize {
        self.kinds.items.len()
    }

    /// The mobs with their data.
    pub fn all_mobs(&self) -> impl Iterator<Item = (EntityId, &MobData)> {
        self.kinds.mobs.iter()
    }

    /// The mobs that were given a path since they last had none or finished one
    /// ([`KindData::pathing`]), in no particular order ([`crate::mob::nav::block_shape_changed`]
    /// sorts what it takes).
    pub fn pathing_mobs(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.kinds.pathing.iter().copied()
    }

    /// Notes that the mob `id` was given a path ([`Self::pathing_mobs`]).
    pub(crate) fn note_pathing(&mut self, id: EntityId) {
        if self.store.contains(id) {
            self.kinds.pathing.insert(id);
        }
    }

    /// Notes that `old` at `pos` was replaced: the mobs and players standing in it go on seeing
    /// it at their feet until their next tick (`Entity.inBlockState` is cached until `baseTick`
    /// or a move into another block).
    pub(crate) fn note_replaced_feet(&mut self, pos: BlockPos, old: BlockState) {
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let block = Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0);
        let (store, replaced) = (&self.store, &mut self.kinds.replaced_feet);
        store.for_each_in(&block, false, |id| {
            let Some(e) = store.get(id) else { return };
            let p = e.pos();
            if BlockPos::containing(p.x, p.y, p.z) != pos
                || !(e.kind() == ids::PLAYER || is_mob_kind(e.kind()))
            {
                return;
            }
            // Of several changes the entity still sees the block before the first one.
            let seen = replaced.entry(id).or_insert((pos, old));
            if seen.0 != pos {
                *seen = (pos, old);
            }
        });
    }

    /// Whether any entity still sees another block at its feet ([`Self::note_replaced_feet`]).
    #[inline]
    pub(crate) fn any_replaced_feet(&self) -> bool {
        !self.kinds.replaced_feet.is_empty()
    }

    /// The block at `pos` the entity `id` stands in as it still sees it
    /// ([`Self::note_replaced_feet`]); `None` when it sees the present one.
    #[inline]
    pub(crate) fn replaced_feet(&self, id: EntityId, pos: BlockPos) -> Option<BlockState> {
        if self.kinds.replaced_feet.is_empty() {
            return None;
        }
        let &(at, old) = self.kinds.replaced_feet.get(&id)?;
        (at == pos).then_some(old)
    }

    /// `Entity.baseTick`: the entity `id` looks at the block at its feet again.
    #[inline]
    pub(crate) fn forget_replaced_feet(&mut self, id: EntityId) {
        if !self.kinds.replaced_feet.is_empty() {
            self.kinds.replaced_feet.remove(&id);
        }
    }

    /// Notes that the brain of `mob` remembers the item entity `item`
    /// ([`KindData::wanted_items`]).
    pub(crate) fn note_wanted_item(&mut self, item: EntityId, mob: EntityId) {
        let mobs = self.kinds.wanted_items.entry(item).or_default();
        if !mobs.contains(&mob) {
            mobs.push(mob);
        }
    }

    /// Forgets mobs of [`Self::pathing_mobs`] that are gone or have no path any more.
    pub(crate) fn forget_pathing(&mut self, ids: &[EntityId]) {
        for id in ids {
            self.kinds.pathing.remove(id);
        }
    }

    /// The mobs with their data, mutably.
    pub fn all_mobs_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut MobData)> {
        self.kinds.mobs.iter_mut()
    }

    /// The experience orbs with their data.
    pub fn all_orbs(&self) -> impl Iterator<Item = (EntityId, &ExperienceOrbData)> {
        self.kinds.experience_orbs.iter()
    }

    /// The leash knots with their data.
    pub fn all_knots(&self) -> impl Iterator<Item = (EntityId, &KnotData)> {
        self.kinds.knots.iter()
    }

    /// The leash knots with their data, mutably.
    pub fn all_knots_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut KnotData)> {
        self.kinds.knots.iter_mut()
    }

    /// Number of leash knots.
    pub fn knot_count(&self) -> usize {
        self.kinds.knots.len()
    }

    /// The primed TNT with their data.
    pub fn all_tnts(&self) -> impl Iterator<Item = (EntityId, &PrimedTntData)> {
        self.kinds.primed_tnts.iter()
    }

    /// `mainSupportingBlockPos` of a mob or player on the ground.
    pub(crate) fn supporting(&self, id: EntityId) -> Option<soulshale_base::BlockPos> {
        self.store.get(id).filter(|e| {
            e.flags()
                .contains(soulshale_world::entity::EntityFlags::ON_GROUND)
        })?;
        self.player(id).map_or_else(
            || self.mob(id).and_then(|m| m.supporting),
            |p| p.survival.supporting.pos,
        )
    }
}

/// [`Entities::player`] from the store and the kind data.
#[inline]
pub(super) fn player_in<'a>(
    store: &soulshale_world::entity::EntityStore,
    kinds: &'a KindData,
    id: EntityId,
) -> Option<&'a PlayerData> {
    let loc = store.loc(id)?;
    if loc.kind != ids::PLAYER {
        return None;
    }
    kinds.players.get(loc.kind_row)
}
